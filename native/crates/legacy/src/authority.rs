//! Legacy parser rows have no power to resolve an active ledger repair,
//! retire a replica, or introduce a second owner for one physical rollout.
use crate::merge::Changes;
use anyhow::{Context, Result, ensure};
use regex::Regex;
use rusqlite::Connection;
use serde_json::Value;
use std::{collections::HashMap, path::Path, sync::LazyLock};

fn physical(path: &str) -> Option<String> {
    static PAGE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^rollout-.*[-_]([a-f0-9]{8}-(?:[a-f0-9]{4}-){3}[a-f0-9]{12})\.jsonl$")
            .unwrap()
    });
    Some(PAGE.captures(Path::new(path).file_name()?.to_str()?)?[1].to_ascii_lowercase())
}

pub fn check(db: &Connection, changes: &Changes, active: &mut Option<usize>) -> Result<()> {
    if changes.is_empty() {
        return Ok(());
    }
    let mut blocked = HashMap::new();
    let mut q = db.prepare(
        "select key,value from schema_meta where key glob 'retained-accounting:*'
        or key glob 'physical-replica-alias:*' or key glob 'paginated-physical:*'
        or key glob 'native-replay-v1:*' or key glob 'history-invalidation-pending:*'",
    )?;
    let mut rows = q.query([])?;
    while let Some(r) = rows.next()? {
        let name: String = r.get(0)?;
        if let Some(key) = name.strip_prefix("history-invalidation-pending:") {
            blocked.insert(key.to_owned(), "history invalidation");
            continue;
        }
        let data: Value = serde_json::from_str(&r.get::<_, String>(1)?)?;
        if name.starts_with("retained-accounting:") {
            for item in data["members"]
                .as_array()
                .context("invalid retained authority")?
            {
                blocked.insert(
                    item["key"].as_str().context("invalid member")?.to_owned(),
                    "retained accounting",
                );
            }
        } else if name.starts_with("physical-replica-alias:") && data["retired"] != true {
            for k in ["owner_key", "mirror_key"] {
                blocked.insert(
                    data[k].as_str().context("invalid replica")?.to_owned(),
                    "physical replica",
                );
            }
        } else if let Some(key) = data["canonical_key"].as_str() {
            blocked.insert(key.to_owned(), "physical ownership");
        } else if let Some(key) = data["target"].as_str() {
            blocked.insert(key.to_owned(), "staged replay");
        }
    }
    let mut owners = HashMap::new();
    let mut affected = HashMap::new();
    let mut q = db.prepare(
        "select file_key,path from files union all select source_key,path from ledger_sources
        where exists(select 1 from ledger_generations g where g.source_id=ledger_sources.source_id
        and g.status in ('trusted','staging'))",
    )?;
    let mut rows = q.query([])?;
    while let Some(r) = rows.next()? {
        let key: String = r.get(0)?;
        let path: String = r.get(1)?;
        let id = physical(&path);
        if let Some(c) = changes.get(&key) {
            *active = Some(c.cache);
            if let Some(reason) = blocked.get(&key) {
                anyhow::bail!("legacy import would displace protected accounting: {reason}")
            }
            ensure!(
                !db.prepare_cached(
                    "select 1 from ledger_sources join ledger_generations
                using(source_id) where source_key=? and status='staging'"
                )?
                .exists([&key])?,
                "legacy import would displace staged history"
            );
            if let Some(id) = &id {
                affected.insert(id.clone(), key.clone());
            }
        }
        let owner = id.unwrap_or(path);
        if let Some(prior) = owners.insert(owner, key.clone())
            && prior != key
        {
            ensure!(
                !changes.contains_key(&prior) && !changes.contains_key(&key),
                "legacy cache overlaps another physical owner"
            );
        }
    }
    if affected.is_empty() {
        return Ok(());
    }
    // A pre-pagination copy cannot establish dependent page authority.
    let mut query = db.prepare(
        "select file_key,state_json from parser_checkpoints where
        json_valid(state_json) and (json_type(state_json,'$.root_metadata.history_base')='object'
        or json_array_length(state_json,'$.history_dependencies')>0)",
    )?;
    let mut rows = query.query([])?;
    while let Some(row) = rows.next()? {
        let state: Value = serde_json::from_str(&row.get::<_, String>(1)?)?;
        for dep in state["history_dependencies"]
            .as_array()
            .into_iter()
            .flatten()
            .chain([&state["root_metadata"]["history_base"]])
        {
            if let Some(parent) = dep["thread_id"]
                .as_str()
                .and_then(|id| affected.get(&id.to_ascii_lowercase()))
            {
                *active = Some(changes[parent].cache);
                anyhow::bail!("legacy import requires dependent history replay");
            }
        }
    }
    Ok(())
}
