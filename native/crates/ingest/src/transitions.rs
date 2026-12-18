use crate::{
    events::aliases,
    project::{checkout, label},
    state::{iso, timestamp},
};
use anyhow::Result;
use chrono::{DateTime, Utc};
use regex::Regex;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::LazyLock,
};

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Candidate {
    pub time: DateTime<Utc>,
    pub task: String,
    pub path: String,
    pub source: String,
}

fn paths(s: &str) -> Vec<String> {
    static ABSOLUTE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"^(?:[a-zA-Z]:[\\/]|/)"#).unwrap());
    let s = s.trim();
    // Match ordinary drive paths when a client recorded the equivalent
    // canonical Windows spelling. Never resolve untrusted arguments here.
    #[cfg(windows)]
    let s = dunce::simplified(Path::new(s)).to_str().unwrap_or(s);
    if ABSOLUTE.is_match(s)
        && !s.contains(['\n', '\r', '\0', '"', '\x60'])
        && !s.split_whitespace().skip(1).any(|w| ABSOLUTE.is_match(w))
    {
        return vec![s.into()];
    }
    // Only path fields are evidence; do not persist arbitrary shell arguments.
    s.split_whitespace()
        .map(|word| word.trim_matches(['"', '\x60']))
        .filter(|p| ABSOLUTE.is_match(p))
        .map(|p| {
            p.trim_end_matches(['.', ',', ';', ':', ')', ']', '}'])
                .to_string()
        })
        .collect()
}

const FUNCTION: &str = "jsonl:response_item:function_call_workdir";
#[cfg(all(test, windows))]
#[test]
fn verbatim_checkout_fields_keep_safe_drive_paths_only() {
    assert_eq!(paths(r"\\?\C:\work\Project Two"), [r"C:\work\Project Two"]);
    for path in [
        r"\\?\C:\work\..\outside",
        r"\\?\UNC\server\project",
        r"\\.\C:\work\project",
        r"\\?\C:\work\CON",
    ] {
        assert!(paths(path).is_empty(), "{path}");
    }
}

impl Candidate {
    pub fn from_arguments(raw: &Value, time: DateTime<Utc>, task: &str) -> Vec<Self> {
        let parsed;
        let args = if let Some(s) = raw.as_str() {
            parsed = serde_json::from_str::<Value>(s).unwrap_or_default();
            &parsed
        } else {
            raw
        };
        paths(args["workdir"].as_str().unwrap_or_default())
            .into_iter()
            .map(|path| Self {
                path,
                time,
                task: task.into(),
                source: FUNCTION.into(),
            })
            .collect()
    }
}

fn from_state(home: &Path, tasks: &HashSet<String>) -> Result<Vec<Candidate>> {
    let path = home.canonicalize()?.join("state_5.sqlite");
    if super::project::checked(path.parent().unwrap(), &path).is_none() || !path.is_file() {
        return Ok(vec![]);
    }
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.execute_batch("pragma trusted_schema=off;pragma query_only=on")?;
    let mut q = db.prepare("select name from pragma_table_info('threads')")?;
    let columns = q
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<HashSet<String>>>()?;
    if !columns.contains("id") || !columns.contains("cwd") {
        return Ok(vec![]);
    }
    let times = ["updated_at_ms", "updated_at", "created_at_ms", "created_at"]
        .into_iter()
        .filter(|c| columns.contains(*c))
        .map(|k| format!("cast({k} as text)"))
        .collect::<Vec<_>>();
    if times.is_empty() {
        return Ok(vec![]);
    }
    let mut query = db.prepare(&format!(
        "select id,cwd,{} from threads where id is not null and cwd is not null",
        times.join(",")
    ))?;
    let mut rows = query.query([])?;
    let mut result = Vec::new();
    while let Some(r) = rows.next()? {
        let task: String = r.get(0)?;
        if !tasks.contains(&task) {
            continue;
        }
        for i in 0..times.len() {
            let Some(raw) = r.get::<_, Option<String>>(2 + i)? else {
                continue;
            };
            let v = raw
                .parse::<i64>()
                .map(Value::from)
                .unwrap_or_else(|_| Value::String(raw));
            if let Some(time) = timestamp(&v) {
                for path in paths(&r.get::<_, String>(1)?) {
                    result.push(Candidate {
                        time,
                        path,
                        task: task.clone(),
                        source: "state_5.sqlite:threads".into(),
                    });
                }
                break;
            }
        }
    }
    Ok(result)
}

fn verify(home: &Path, path: &str) -> Option<(String, String)> {
    let path = Path::new(path);
    if !path.is_absolute() {
        return None;
    }
    let resolved = super::project::checked(home, path)?;
    let key = checkout(home, &resolved)?.origin;
    if !key.starts_with("https://") {
        return None;
    }
    Some((key, resolved.to_str()?.into()))
}

pub fn refresh(db: &Connection, home: &Path, project_root: &Path) -> Result<bool> {
    let mut query = db.prepare("select thread_id from dirty_transition_tasks")?;
    let tasks = query
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<HashSet<String>>>()?;
    if tasks.is_empty() {
        return Ok(false);
    }
    let mut candidates = from_state(home, &tasks).unwrap_or_default();
    let mut query = db.prepare(
        "select c.timestamp_us, c.thread_id, c.raw_path from dirty_transition_tasks d
         join transition_candidates c using(thread_id) join ledger_sources s on s.source_key=c.file_key
         join ledger_generations g on g.source_id=s.source_id and g.status='trusted'",
    )?;
    let mut rows = query.query([])?;
    while let Some(r) = rows.next()? {
        if let Some(time) = DateTime::from_timestamp_micros(r.get(0)?) {
            candidates.push(Candidate {
                time,
                task: r.get(1)?,
                path: r.get(2)?,
                source: FUNCTION.into(),
            });
        }
    }
    let mut verified = HashMap::new();
    let mut observations = Vec::new();
    for c in candidates {
        let Some((key, path)) = verified
            .entry(c.path.clone())
            .or_insert_with(|| verify(project_root, &c.path))
        else {
            continue;
        };
        observations.push((c.time, c.task, key.clone(), path.clone(), c.source));
    }
    observations.sort();
    let mut changed=db.execute(
        "delete from project_transitions where owner_thread_id='' or owner_thread_id in (select thread_id
         from dirty_transition_tasks)",[])?!=0;
    let mut seen = HashSet::new();
    let mut predecessor = db.prepare(
        "select u.project_key, u.project_label, u.project_aliases_json
         from usage_records u join ledger_sources s on s.source_key=u.file_key
         join ledger_generations g on g.source_id=s.source_id and g.status='trusted'
         where session_id=? and timestamp_us<? order by timestamp_us desc, file_path desc, turn_id desc,
         project_key desc, project_label desc, file_key desc, record_index desc limit 1",
    )?;
    let mut insert = db.prepare(
        "insert into project_transitions(owner_thread_id, source_key, source_label, target_key,
         target_label,
         effective_from, confidence, evidence_json, thread_ids_json) values(?,?,?,?,?,?,100,?,?)",
    )?;
    for (time, task, key, path, source) in observations {
        let Some((from, name, others)) = predecessor
            .query_row((&task, time.timestamp_micros()), |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .optional()?
        else {
            continue;
        };
        if from == key
            || serde_json::from_str::<Vec<String>>(&others)?.contains(&key)
            || !seen.insert((task.clone(), from.clone(), key.clone()))
        {
            continue;
        }
        let evidence =
            format!("verified repo path {path} -> {key} (thread {task}, source {source})");
        insert.execute(params![
            task,
            from,
            name,
            key,
            label(&key),
            iso(time),
            aliases(&[evidence]),
            aliases(std::slice::from_ref(&task))
        ])?;
        changed = true;
    }
    db.execute("delete from dirty_transition_tasks", [])?;
    db.execute(
        "update schema_meta set value='0' where key='project_transitions_dirty' and value!='0'",
        [],
    )?;
    if changed {
        db.execute_batch(
            "delete from ledger_transitions;
             insert into ledger_transitions(owner_task_id, source_key, source_label, target_key, target_label,
             effective_from, confidence, evidence_json, task_ids_json)
             select owner_thread_id, source_key, source_label, target_key, target_label, effective_from,
             confidence, evidence_json, thread_ids_json
             from project_transitions order by effective_from, source_key, target_key",
        )?;
    }
    Ok(changed)
}
