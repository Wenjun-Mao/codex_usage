//! Materialize nullable schema-8 rows without re-parsing session files. The
//! context key is shared with the Python ledger (including ASCII JSON escapes).
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, Row, params};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fmt::Write,
};

pub fn ascii(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.encode_utf16() {
        if c < 127 {
            out.push(c as u8 as char)
        } else {
            write!(out, "\\u{c:04x}").unwrap()
        }
    }
    out
}

#[derive(Clone)]
struct Project {
    key: String,
    label: String,
    aliases: Vec<String>,
    repo: String,
    branch: String,
}

impl Project {
    fn load(row: &Row) -> Result<Self> {
        let aliases = row.get::<_, String>("project_aliases_json")?;
        Ok(Self {
            key: row.get("project_key")?,
            label: row.get("project_label")?,
            aliases: serde_json::from_str(if aliases.is_empty() { "[]" } else { &aliases })?,
            repo: text(row, "git_repository_url")?,
            branch: text(row, "git_branch")?,
        })
    }

    fn inherit(&mut self, owner: &Self) {
        if !self.repo.is_empty() && !owner.aliases.contains(&self.key) {
            return;
        }
        let mut aliases = vec![];
        for key in std::iter::once(&self.key)
            .chain(&self.aliases)
            .chain(&owner.aliases)
        {
            if !key.is_empty() && key != &owner.key && !aliases.contains(key) {
                aliases.push(key.clone());
            }
        }
        *self = Self {
            aliases,
            ..owner.clone()
        };
    }

    fn save(&self, db: &Connection, row: &Row) -> Result<(i64, i64)> {
        let aliases = self
            .aliases
            .iter()
            .map(serde_json::to_string)
            .collect::<serde_json::Result<Vec<_>>>()?;
        let aliases = ascii(&format!("[{}]", aliases.join(", ")));
        let id:i64=db.prepare_cached("insert into ledger_projects(project_key,label,aliases_json,repository_url)
            values(?1,coalesce(nullif(?2,''),?1),?3,?4) on conflict(project_key) do update set
            label=excluded.label,aliases_json=excluded.aliases_json,repository_url=excluded.repository_url
            returning project_id")?.query_row(params![fallback(&self.key),self.label,aliases,self.repo],|r|r.get(0))?;
        let (cwd, effort, mode) = (
            text(row, "cwd")?,
            text(row, "effort")?,
            text(row, "collaboration_mode")?,
        );
        let fields = (id, &cwd, &self.repo, &self.branch, &effort, &mode, &aliases);
        let key = hex::encode(Sha256::digest(ascii(&serde_json::to_string(&fields)?)));
        db.prepare_cached(
            "insert or ignore into ledger_contexts(context_key,project_id,cwd,repository_url,
            git_branch,effort,collaboration_mode,project_aliases_json) values(?,?,?,?,?,?,?,?)",
        )?
        .execute(params![
            key,
            id,
            cwd,
            self.repo,
            self.branch,
            effort,
            mode,
            aliases
        ])?;
        let context = db
            .prepare_cached("select context_id from ledger_contexts where context_key=?")?
            .query_row([key], |r| r.get(0))?;
        Ok((id, context))
    }
}

fn text(row: &Row, name: &str) -> rusqlite::Result<String> {
    Ok(row.get::<_, Option<String>>(name)?.unwrap_or_default())
}
fn fallback(value: &str) -> &str {
    if value.is_empty() { "unknown" } else { value }
}

#[derive(Default)]
pub struct Events {
    parents: HashMap<String, Option<Project>>,
}

impl Events {
    fn parent(&mut self, db: &Connection, task: String) -> Result<Option<Project>> {
        let mut task = task;
        let mut seen = HashSet::new();
        let mut chain = vec![];
        let mut result = loop {
            if task.is_empty() {
                break None;
            }
            ensure!(seen.insert(task.clone()), "cyclic legacy ownership");
            if let Some(p) = self.parents.get(&task) {
                break p.clone();
            }
            let mut stmt=db.prepare_cached("select u.* from usage_records u join ledger_sources s on s.source_key=u.file_key
                join ledger_generations g using(source_id) where u.session_id=? and g.status='trusted'
                and u.git_repository_url!='' order by u.file_key desc,u.record_index desc limit 1")?;
            let mut rows = stmt.query([&task])?;
            let Some(row) = rows.next()? else {
                self.parents.insert(task, None);
                break None;
            };
            chain.push((task, Project::load(row)?));
            task = text(row, "parent_thread_id")?;
        };
        for (id, mut p) in chain.into_iter().rev() {
            if let Some(root) = &result {
                p.inherit(root)
            }
            result = Some(p);
            self.parents.insert(id, result.clone());
        }
        Ok(result)
    }

    pub fn write(
        &mut self,
        db: &Connection,
        key: &str,
        generation: i64,
        start: i64,
        count: i64,
    ) -> Result<()> {
        let title = db
            .prepare_cached("select session_id from session_metadata where file_key=?")?
            .query_row([key], |r| r.get::<_, String>(0))
            .optional()?
            .unwrap_or_else(|| key.into());
        let mut select=db.prepare_cached("select * from usage_records where file_key=? and record_index>=? order by record_index")?;
        let mut rows = select.query((key, start))?;
        let mut index = start;
        while let Some(row) = rows.next()? {
            ensure!(
                row.get::<_, i64>("record_index")? == index,
                "sparse parser index"
            );
            let parent = text(row, "parent_thread_id")?;
            let mut p = Project::load(row)?;
            if let Some(root) = self.parent(db, parent.clone())? {
                p.inherit(&root)
            }
            let (project, context) = p.save(db, row)?;
            let model = text(row, "model")?;
            db.prepare_cached("insert or ignore into ledger_models(model_key) values(?)")?
                .execute([fallback(&model)])?;
            let model: i64 = db
                .prepare_cached("select model_id from ledger_models where model_key=?")?
                .query_row([fallback(&model)], |r| r.get(0))?;
            let timestamp =
                chrono::DateTime::parse_from_rfc3339(&text(row, "timestamp")?)?.to_utc();
            let precision = if timestamp.timestamp_subsec_micros() == 0 {
                chrono::SecondsFormat::Secs
            } else {
                chrono::SecondsFormat::Micros
            };
            let at = timestamp.to_rfc3339_opts(precision, false);
            let micros = ((timestamp.timestamp_micros() as f64 / 1e6) * 1e6) as i64;
            let session = text(row, "session_id")?;
            let role = text(row, "usage_role")?;
            db.prepare_cached("insert into ledger_tasks(task_id,parent_task_id,usage_role,title,project_id,cwd,first_seen_at,last_seen_at)
                values(?1,?2,?3,?4,?5,?6,?7,?7) on conflict(task_id) do update set parent_task_id=excluded.parent_task_id,
                usage_role=excluded.usage_role,project_id=excluded.project_id,cwd=excluded.cwd,
                last_seen_at=max(ledger_tasks.last_seen_at,excluded.last_seen_at)")?
                .execute(params![session,parent,role,title,project,text(row,"cwd")?,at])?;
            let n = |name: &str| row.get::<_, i64>(name);
            db.prepare_cached("insert into ledger_usage_events(generation_id,source_record_index,timestamp,timestamp_us,
                task_id,turn_id,model_id,context_id,parent_task_id,usage_role,input_tokens,cached_input_tokens,
                cache_write_input_tokens,output_tokens,reasoning_output_tokens,total_tokens)
                values(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)")?.execute(params![
                generation,index,at,micros,session,text(row,"turn_id")?,model,context,parent,role,
                n("input_tokens")?,n("cached_input_tokens")?,n("cache_write_input_tokens")?,
                n("output_tokens")?,n("reasoning_output_tokens")?,n("total_tokens")?])?;
            index += 1;
        }
        ensure!(index == count, "incomplete normalized event index");
        Ok(())
    }
}
