use crate::{
    checkpoint::{DEPENDENCY, INVALID},
    inventory::Physical,
    state::Boundary,
};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

pub const PENDING: &str = "history-invalidation-pending:";
const EPOCH: &str = "history-invalidation:";
pub fn epoch(db: &Connection, key: &str) -> Result<u64> {
    let value = |prefix: &str| {
        db.prepare_cached("select value from schema_meta where key=?")?
            .query_row([format!("{prefix}{key}")], |r| r.get::<_, String>(0))
            .optional()
    };
    let raw = value(EPOCH)?.unwrap_or_else(|| "0".into());
    let n = raw.parse::<u64>()?;
    ensure!(
        n.to_string() == raw && value(PENDING)?.is_none_or(|p| n > 0 && p == raw),
        INVALID
    );
    Ok(n)
}

pub fn complete(db: &Connection, key: &str, target: &str) -> Result<()> {
    epoch(db, key)?;
    if key != target {
        db.execute(
            "update schema_meta set key=? where key=?",
            (format!("{EPOCH}{target}"), format!("{EPOCH}{key}")),
        )?;
    }
    for prefix in [
        PENDING,
        "history-upgrade:",
        "native-language-v1:",
        "native-upgrade:",
    ] {
        db.execute(
            "delete from schema_meta where key=?",
            [format!("{prefix}{key}")],
        )?;
    }
    Ok(())
}

pub fn descendants(db: &Connection, paths: &[&str], exclude: &str) -> Result<HashSet<String>> {
    let mut queue: Vec<_> = paths
        .iter()
        .filter_map(|s| Physical::parse(Path::new(s)).map(|p| p.physical))
        .collect();
    if queue.is_empty() {
        return Ok(HashSet::new());
    }
    let mut edges = HashMap::<String, Vec<String>>::new();
    let mut ids = HashMap::new();
    let mut dirty = HashSet::new();
    let mut q = db.prepare(
        "select file_key,path,state_json from files join parser_checkpoints using(file_key)",
    )?;
    let mut rows = q.query([])?;
    while let Some(r) = rows.next()? {
        let k: String = r.get(0)?;
        if k == exclude {
            continue;
        }
        let path: String = r.get(1)?;
        if let Some(p) = Physical::parse(Path::new(&path)) {
            ids.insert(k.clone(), p.physical);
        }
        let v = serde_json::from_str::<Value>(&r.get::<_, String>(2)?).unwrap_or_default();
        let deps = &v["history_dependencies"];
        let mut malformed = !v.is_object() || (!deps.is_null() && !deps.is_array());
        let direct = &v["root_metadata"]["history_base"];
        for item in deps
            .as_array()
            .into_iter()
            .flatten()
            .chain((!direct.is_null()).then_some(direct))
        {
            if let Ok(Some(b)) = Boundary::parse(item) {
                edges
                    .entry(b.thread_id.to_ascii_lowercase())
                    .or_default()
                    .push(k.clone());
            } else {
                malformed = true;
            }
        }
        if malformed {
            if let Some(id) = ids.get(&k) {
                queue.push(id.clone());
            }
            dirty.insert(k);
        }
    }
    while let Some(id) = queue.pop() {
        for k in edges.remove(&id).unwrap_or_default() {
            if dirty.insert(k.clone())
                && let Some(child) = ids.get(&k)
            {
                queue.push(child.clone());
            }
        }
    }
    for key in &dirty {
        let n = epoch(db, key)?
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!(INVALID))?;
        for prefix in [EPOCH, PENDING] {
            db.execute(
                "insert or replace into schema_meta values(?,?)",
                (format!("{prefix}{key}"), n.to_string()),
            )?;
        }
        db.execute(
            "update files set error=? where file_key=?",
            (DEPENDENCY, &key),
        )?;
        db.execute(
            "update ledger_sources set error=?1,is_stale=1,stale_reason=?1 where source_key=?2",
            (DEPENDENCY, key),
        )?;
    }
    Ok(dirty)
}
