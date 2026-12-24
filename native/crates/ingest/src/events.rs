use crate::{
    inventory::{Source, sha},
    project::{Parents, Project},
    state::iso,
};
use anyhow::{Result, ensure};
use rusqlite::{Connection, params};
use std::{collections::HashMap, fmt::Write};

pub struct Job {
    pub audio: crate::audio::Publication,
    pub key: String,
    pub title: String,
    pub generation: i64,
    pub start: i64,
    pub count: i64,
}

impl crate::store::Store<'_> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn facts(
        &self,
        key: &str,
        s: &Source,
        root: &crate::state::Metadata,
        records: &[crate::parser::Record],
        candidates: &[crate::transitions::Candidate],
        start: i64,
        first_candidate: i64,
    ) -> Result<()> {
        let db = self.db;
        let mut insert=db.prepare_cached(
            "insert into usage_records (file_key, file_path, record_index, timestamp, timestamp_us, session_id,
             turn_id, model, effort, collaboration_mode, project_key, project_label, project_aliases_json, cwd,
             git_repository_url, git_branch,
             parent_thread_id, usage_role, input_tokens, cached_input_tokens, cache_write_input_tokens,
             output_tokens, reasoning_output_tokens, total_tokens)
             values(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
        )?;
        for (i, r) in records.iter().enumerate() {
            let p = &r.project;
            let [a, b, c, d, e, f] = r.usage.array();
            insert.execute(params![
                key,
                s.name(),
                start + i as i64,
                iso(r.time),
                r.time.timestamp_micros(),
                r.task,
                r.turn,
                r.model,
                r.effort,
                r.mode,
                p.key,
                p.label,
                aliases(&p.aliases),
                p.cwd,
                p.repository,
                p.branch,
                r.parent,
                r.role,
                a,
                b,
                c,
                d,
                e,
                f
            ])?;
        }
        let mut candidate=db.prepare_cached(
            "insert into transition_candidates(file_key, candidate_index, timestamp, timestamp_us, thread_id,
             raw_path, source)
             values(?,?,?,?,?,?,?)",
        )?;
        for (i, c) in candidates.iter().enumerate() {
            candidate.execute(params![
                key,
                first_candidate + i as i64,
                iso(c.time),
                c.time.timestamp_micros(),
                c.task,
                c.path,
                c.source
            ])?;
        }
        let mut dirty =
            db.prepare_cached("insert or ignore into dirty_transition_tasks(thread_id) values(?)")?;
        dirty.execute([&root.session_id])?;
        for c in candidates {
            if c.task != root.session_id {
                dirty.execute([&c.task])?;
            }
        }
        for r in records {
            if r.task != root.session_id {
                dirty.execute([&r.task])?;
            }
        }
        Ok(())
    }
}

// Python json.dumps uses ASCII escapes, including UTF-16 surrogate pairs.
pub fn ascii_json(s: &str) -> String {
    if s.bytes().all(|b| b < 127) {
        return s.to_string();
    }
    let mut output = String::with_capacity(s.len());
    for c in s.encode_utf16() {
        if c < 127 {
            output.push(c as u8 as char)
        } else {
            write!(output, "\\u{c:04x}").unwrap()
        }
    }
    output
}

pub fn aliases(values: &[String]) -> String {
    let items = values
        .iter()
        .map(|v| ascii_json(&serde_json::to_string(v).unwrap()))
        .collect::<Vec<_>>();
    format!("[{}]", items.join(", "))
}

#[derive(Default)]
pub struct Dimensions {
    parents: Parents,
    models: HashMap<String, i64>,
    contexts: HashMap<(Project, String, String), (i64, i64)>,
}
impl Dimensions {
    fn context(
        &mut self,
        db: &Connection,
        p: Project,
        effort: String,
        mode: String,
    ) -> Result<(i64, i64)> {
        let identity = (p, effort, mode);
        if let Some(ids) = self.contexts.get(&identity) {
            return Ok(*ids);
        }
        let (p, effort, mode) = &identity;
        let aliases = aliases(&p.aliases);
        let project:i64 = db.prepare_cached(
            "insert into ledger_projects(project_key, label, aliases_json, repository_url) values(?,?,?,?)
             on conflict(project_key) do update set label=excluded.label, aliases_json=excluded.aliases_json,
             repository_url=excluded.repository_url
             returning project_id",
        )?
        .query_row(params![p.key,p.label,aliases,p.repository],|r|r.get(0))?;
        let key = sha(ascii_json(&serde_json::to_string(&(
            project,
            &p.cwd,
            &p.repository,
            &p.branch,
            effort,
            mode,
            &aliases,
        ))?));
        db.prepare_cached(
            "insert or ignore into ledger_contexts(context_key, project_id, cwd, repository_url, git_branch,
             effort, collaboration_mode, project_aliases_json)
             values(?,?,?,?,?,?,?,?)",
        )?
        .execute(params![key,project,p.cwd,p.repository,p.branch,effort,mode,aliases])?;
        let context = db
            .prepare_cached("select context_id from ledger_contexts where context_key=?")?
            .query_row([key], |r| r.get(0))?;
        self.contexts.insert(identity, (project, context));
        Ok((project, context))
    }

    fn model(&mut self, db: &Connection, key: String) -> Result<i64> {
        if let Some(&id) = self.models.get(&key) {
            return Ok(id);
        }
        db.prepare_cached("insert or ignore into ledger_models(model_key) values(?)")?
            .execute([&key])?;
        let id = db
            .prepare_cached("select model_id from ledger_models where model_key=?")?
            .query_row([&key], |r| r.get(0))?;
        self.models.insert(key, id);
        Ok(id)
    }

    pub fn materialize(&mut self, db: &Connection, job: Job) -> Result<()> {
        let mut query = db.prepare_cached(
            "select record_index, timestamp, timestamp_us, session_id, turn_id, model, effort,
             collaboration_mode,
             project_key, project_label, project_aliases_json, cwd, git_repository_url, git_branch,
             parent_thread_id, usage_role,
             input_tokens, cached_input_tokens, cache_write_input_tokens, output_tokens,
             reasoning_output_tokens, total_tokens
             from usage_records where file_key=? and record_index>=? order by record_index",
        )?;
        let mut rows = query.query((&job.key, job.start))?;
        let mut task=db.prepare_cached(
            "insert into ledger_tasks(task_id, parent_task_id, usage_role, title, project_id, cwd,
             first_seen_at, last_seen_at)
             values(?1,?2,?3,?4,?5,?6,?7,?7) on conflict(task_id) do update set
             parent_task_id=excluded.parent_task_id, usage_role=excluded.usage_role,
             project_id=excluded.project_id, cwd=excluded.cwd, last_seen_at=max(ledger_tasks.last_seen_at,
             excluded.last_seen_at)",
        )?;
        let mut event=db.prepare_cached(
            "insert into ledger_usage_events(generation_id, source_record_index, timestamp, timestamp_us,
             task_id, turn_id,
             model_id, context_id, parent_task_id, usage_role, input_tokens, cached_input_tokens,
             cache_write_input_tokens, output_tokens, reasoning_output_tokens, total_tokens)
             values(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
        )?;
        let mut index = job.start;
        while let Some(r) = rows.next()? {
            ensure!(index == r.get::<_, i64>(0)?, "sparse parser index");
            let t = |i| r.get::<_, String>(i);
            let n = |i| r.get::<_, i64>(i);
            let mut p = Project {
                key: t(8)?,
                label: t(9)?,
                aliases: serde_json::from_str(&t(10)?)?,
                cwd: t(11)?,
                repository: t(12)?,
                branch: t(13)?,
            };
            let parent = t(14)?;
            if !parent.is_empty()
                && let Some(root) = self.parents.resolve(db, &parent)?
            {
                p = p.inherit(&root)
            }
            let (project, context) = self.context(db, p, t(6)?, t(7)?)?;
            let model = self.model(db, t(5)?)?;
            task.execute(params![
                t(3)?,
                parent,
                t(15)?,
                job.title,
                project,
                t(11)?,
                t(1)?
            ])?;
            event.execute(params![
                job.generation,
                index,
                t(1)?,
                n(2)?,
                t(3)?,
                t(4)?,
                model,
                context,
                parent,
                t(15)?,
                n(16)?,
                n(17)?,
                n(18)?,
                n(19)?,
                n(20)?,
                n(21)?
            ])?;
            index += 1;
        }
        ensure!(index == job.count, "incomplete normalized generation");
        job.audio.publish(db, job.generation, &mut self.parents)
    }
}
