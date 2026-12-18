use crate::inventory::{Source, open_regular};
use crate::project::{self, Project};
use anyhow::Result;
use chrono::DateTime;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Read};
use std::path::Path;
use std::sync::atomic::AtomicBool;

const LIMIT: u64 = 1 << 20;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Metadata {
    pub id: String,
    pub parent: String,
    pub child: bool,
    pub project: Project,
    pub diagnostic: String,
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

fn decode(row: &Value, stem: &str) -> std::result::Result<Metadata, &'static str> {
    let p = &row["payload"];
    let boundary = &p["history_base"];
    if !boundary.is_null()
        && (text(&boundary["thread_id"]).is_empty()
            || boundary["end_ordinal_exclusive"].as_u64().unwrap_or(0) == 0
            || !boundary["end_byte_offset"].is_u64())
    {
        return Err("paginated_history_invalid_reference");
    }
    if [&row["ordinal"], &p["forked_from_ordinal_exclusive"]]
        .iter()
        .any(|v| !v.is_null() && !v.is_u64())
    {
        return Err("paginated_history_invalid_ordinal");
    }
    let id = match text(&p["id"]).trim() {
        "" => stem,
        id => id,
    };
    let agent = &p["source"]["subagent"];
    let mut parent = "";
    if agent.is_object() {
        parent = text(&agent["thread_spawn"]["parent_thread_id"]).trim();
        if parent.is_empty() {
            parent = text(&p["parent_thread_id"]).trim();
        }
        if parent.is_empty() && agent["other"] == "guardian" {
            let owner = text(&p["session_id"]).trim();
            if owner != id {
                parent = owner;
            }
        }
    }
    Ok(Metadata {
        id: id.to_owned(),
        parent: parent.to_owned(),
        child: agent.is_object(),
        project: project::resolve(id, text(&p["cwd"]), text(&p["git"]["repository_url"])),
        diagnostic: String::new(),
    })
}

fn read(source: &Source, stem: &str) -> io::Result<std::result::Result<Metadata, &'static str>> {
    let file = source.open()?;
    let mut reader = BufReader::new(file.take(LIMIT + 1));
    let mut line = Vec::new();
    let mut remaining = LIMIT;
    while remaining > 0 {
        line.clear();
        let n = reader.read_until(b'\n', &mut line)? as u64;
        if n == 0 {
            break;
        }
        if n > remaining {
            return Ok(Err("session_meta_limit_exceeded"));
        }
        remaining -= n;
        if let Ok(row) = serde_json::from_slice::<Value>(&line)
            && row["type"] == "session_meta"
        {
            return Ok(decode(&row, stem));
        }
    }
    Ok(Err("session_meta_missing"))
}

pub(crate) fn inspect(source: &Source) -> Metadata {
    let stem = source
        .path
        .file_stem()
        .and_then(|v| v.to_str())
        .unwrap_or("unknown");
    read(source, stem)
        .unwrap_or(Err("session_meta_unreadable"))
        .unwrap_or_else(|diagnostic| Metadata {
            id: stem.to_owned(),
            parent: String::new(),
            child: false,
            project: project::resolve(stem, "", ""),
            diagnostic: diagnostic.to_owned(),
        })
}

// Titles are for the current display only, never persisted in our cache.
pub(crate) fn titles(
    home: &Path,
    cancel: &AtomicBool,
    ids: &std::collections::HashSet<&str>,
) -> Result<HashMap<String, String>> {
    let Ok(file) = open_regular(&home.join("session_index.jsonl")) else {
        return Ok(HashMap::new());
    };
    let size = file.metadata()?.len();
    let mut reader = BufReader::new(file.take(size));
    let mut by_id = HashMap::new();
    let mut buf = Vec::new();
    let mut skipping = false;
    loop {
        crate::check(cancel)?;
        buf.clear();
        let Ok(n) = (&mut reader).take(LIMIT + 1).read_until(b'\n', &mut buf) else {
            return Ok(HashMap::new());
        };
        if n == 0 {
            break;
        }
        if skipping || n as u64 > LIMIT {
            skipping = !buf.ends_with(b"\n");
            continue;
        }
        let Ok(value) = serde_json::from_slice::<Value>(&buf) else {
            continue;
        };
        let id = text(&value["id"]);
        if !ids.contains(id) {
            continue;
        }
        let updated = DateTime::parse_from_rfc3339(text(&value["updated_at"])).ok();
        let title = match text(&value["thread_name"]) {
            "" => text(&value["title"]),
            t => t,
        };
        let existing = by_id.entry(id.to_owned()).or_insert((None, String::new()));
        if updated >= existing.0 {
            *existing = (updated, title.to_owned());
        }
    }
    Ok(by_id
        .into_iter()
        .filter_map(|(id, (_, t))| (!t.is_empty()).then_some((id, t)))
        .collect())
}
