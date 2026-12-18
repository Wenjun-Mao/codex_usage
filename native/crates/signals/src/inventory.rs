use crate::{
    session::Session,
    settle,
    source::{Cursor, Source},
};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

pub fn meta(db: &Connection, key: &str) -> Result<Option<String>> {
    Ok(db
        .prepare_cached("SELECT value FROM ledger_meta WHERE key=?")?
        .query_row([key], |r| r.get(0))
        .optional()?)
}

pub fn put(db: &Connection, key: &str, value: &str) -> Result<()> {
    db.prepare_cached(
        "INSERT INTO ledger_meta(key,value) VALUES (?,?) ON CONFLICT(key)
        DO UPDATE SET value=excluded.value WHERE value!=excluded.value",
    )?
    .execute([key, value])?;
    Ok(())
}

pub fn cursor_key(id: i64) -> String {
    format!("native-signals-v1:{id}")
}

pub fn source(db: &Connection, id: i64) -> Result<Option<Source>> {
    let mut stmt=db.prepare_cached("SELECT g.generation_id,s.source_key,s.path,g.record_count,
        g.captured_size,g.head_sha256,g.boundary_sha256,s.source_device,s.source_inode,s.is_missing
        FROM ledger_generations g JOIN ledger_sources s USING(source_id) WHERE g.generation_id=? AND g.status='trusted'")?;
    Ok(stmt
        .query_row([id], |r| {
            Ok(Source {
                generation: r.get(0)?,
                key: r.get(1)?,
                path: r.get::<_, String>(2)?.into(),
                records: r.get(3)?,
                size: r.get::<_, i64>(4)? as u64,
                head: r.get(5)?,
                boundary: r.get(6)?,
                device: r.get::<_, String>(7)?.parse().unwrap_or(0),
                inode: r.get::<_, String>(8)?.parse().unwrap_or(0),
                missing: r.get(9)?,
            })
        })
        .optional()?)
}

// Only reconsider identities from generations entering or leaving the trusted
// set. A non-winning conflicting copy retiring must unblock the winner too.
pub fn reconcile(db: &Connection) -> Result<bool> {
    const KEY: &str = "native-signals-trusted-v1";
    let prior = meta(db, KEY)?;
    let current = db
        .prepare("SELECT generation_id FROM ledger_generations WHERE status='trusted'")?
        .query_map([], |r| r.get::<_, i64>(0))?
        .collect::<rusqlite::Result<BTreeSet<_>>>()?;
    let encoded = serde_json::to_string(&current)?;
    if prior.as_deref() == Some(&encoded) {
        return Ok(false);
    }
    let mut ids = settle::Ids::new();
    // A replacement may shift every timing index. Images instead have a
    // stable call identity and can already be installed by the language
    // transaction. Never clear them on discovery or a failed replay.
    let replacements = db
        .prepare_cached(
            "SELECT g.generation_id FROM ledger_generations g
        JOIN ledger_sources s USING(source_id)
        WHERE g.status='trusted' AND g.generation_number>1
          AND EXISTS(SELECT 1 FROM schema_meta WHERE key='native-language-v1:'||s.source_key)
          AND NOT EXISTS(SELECT 1 FROM speed_recovery WHERE generation_id=g.generation_id)",
        )?
        .query_map([], |r| r.get::<_, i64>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for id in replacements {
        if let Some(s) = source(db, id)? {
            clear_old_cache(db, &s)?;
        }
    }
    if let Some(known) = prior {
        let old = serde_json::from_str::<BTreeSet<i64>>(&known)?;
        for &id in old.symmetric_difference(&current) {
            settle::affected(db, id, &mut ids)?
        }
    } else {
        let mut stmt =
            db.prepare("SELECT generation_id FROM ledger_generations WHERE status!='trusted'")?;
        for row in stmt.query_map([], |r| r.get::<_, i64>(0))? {
            settle::affected(db, row?, &mut ids)?
        }
    }
    put(db, KEY, &encoded)?;
    let changed = !ids.is_empty();
    settle::resolve(db, ids)?;
    Ok(changed)
}

fn python_cursor(db: &Connection, s: &Source) -> Result<Option<Cursor>> {
    let cp=db.prepare_cached("SELECT state_json,session_id,next_candidate_index FROM parser_checkpoints
        WHERE file_key=? AND byte_offset=? AND next_record_index=? AND head_sha256=? AND boundary_sha256=?
        AND source_device=? AND source_inode=?")?.query_row(
        params![s.key,s.size as i64,s.records,s.head,s.boundary,s.device.to_string(),s.inode.to_string()],|r|Ok(Cursor{
            byte_offset:s.size,next_record_index:s.records,next_candidate_index:r.get(2)?,
            source_device:s.device,source_inode:s.inode,head_sha256:s.head.clone(),boundary_sha256:s.boundary.clone(),
            session_id:r.get(1)?,state_json:r.get(0)?
        })).optional()?;
    let Some(mut cp) = cp else { return Ok(None) };
    let Some(state) = Session::restore(&cp.state_json) else {
        return Ok(None);
    };
    if state.task() != cp.session_id {
        return Ok(None);
    }
    // Retain only signal metadata, not e.g. the full source descriptor.
    cp.state_json = serde_json::to_string(&state)?;
    Ok(Some(cp))
}

fn has_facts(db: &Connection, s: &Source) -> Result<bool> {
    Ok(db
        .prepare_cached("SELECT count(*)=? FROM ledger_speed_facts WHERE generation_id=?")?
        .query_row(params![s.records, s.generation], |r| r.get(0))?)
}

// The language writer will replace a Python parser checkpoint on append.
// Preserve its signal-only fields ahead of that point, without source I/O
// or a report revision bump. Older ledgers are adopted in bounded batches.
pub fn adopt(db: &Connection) -> Result<()> {
    let candidates = db
        .prepare_cached(
            "SELECT g.generation_id FROM ledger_generations g
         JOIN ledger_sources s USING(source_id)
         JOIN speed_recovery r USING(generation_id)
         JOIN parser_checkpoints p ON p.file_key=s.source_key
         WHERE g.status='trusted' AND r.status!='pending' AND r.reason IN ('','no_usable_timing')
           AND r.target_offset=g.captured_size AND p.byte_offset=g.captured_size
           AND NOT EXISTS(SELECT 1 FROM ledger_meta WHERE key='native-signals-v1:'||g.generation_id)
           AND NOT EXISTS(SELECT 1 FROM schema_meta WHERE key='native-language-v1:'||s.source_key)
         ORDER BY g.generation_id DESC LIMIT 128",
        )?
        .query_map([], |r| r.get::<_, i64>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for id in candidates {
        if let Some(s) = source(db, id)?
            && let Some(cp) = python_cursor(db, &s)?
            && has_facts(db, &s)?
        {
            put(db, &cursor_key(id), &serde_json::to_string(&cp)?)?;
        }
    }
    Ok(())
}

fn clear_old_cache(db: &Connection, s: &Source) -> Result<()> {
    for table in [
        "speed_cache_facts",
        "speed_cache_uncertain_tools",
        "speed_cache_tools",
        "speed_cache_dirty",
    ] {
        db.prepare_cached(&format!("DELETE FROM {table} WHERE file_key=?"))?
            .execute([&s.key])?;
    }
    Ok(())
}

#[derive(Default)]
pub struct Schedule {
    pub discovered: bool,
    pub prior: BTreeMap<i64, (String, String)>,
}

pub fn schedule(db: &Connection) -> Result<Schedule> {
    let mut work = Schedule::default();
    let phase = meta(db, "speed_inventory_phase")?
        .as_deref()
        .unwrap_or("0")
        .parse::<u64>()?;
    let order = if phase % 2 == 0 {
        "latest DESC,g.generation_id DESC"
    } else {
        "g.generation_id"
    };
    let entries=db.prepare_cached(&format!("SELECT g.generation_id,
        (SELECT coalesce(max(timestamp_us),0) FROM ledger_usage_events WHERE generation_id=g.generation_id) latest,
        r.target_offset, r.status, r.checkpoint_json,
        EXISTS(SELECT 1 FROM schema_meta WHERE key='native-language-v1:'||s.source_key),r.reason
        FROM ledger_generations g JOIN ledger_sources s USING(source_id) LEFT JOIN speed_recovery r USING(generation_id)
        WHERE g.status='trusted' AND (r.generation_id IS NULL OR r.target_offset!=g.captured_size)
        ORDER BY {order} LIMIT 128"))?.query_map([],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,
        r.get::<_,Option<i64>>(2)?,r.get::<_,Option<String>>(3)?,r.get::<_,Option<String>>(4)?,
        r.get::<_,bool>(5)?,r.get::<_,Option<String>>(6)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if entries.is_empty() {
        return Ok(work);
    }
    let served = db.query_row(
        "SELECT coalesce(max(served),0) FROM speed_recovery",
        [],
        |r| r.get::<_, i64>(0),
    )?;
    for (id, latest, old, status, checkpoint, native, reason) in entries {
        let Some(s) = source(db, id)? else { continue };
        ensure!(
            old.is_none_or(|n| n >= 0 && n as u64 <= s.size),
            "trusted signal generation shrank"
        );
        let mut result = ("pending", "");
        let mut resume = checkpoint.unwrap_or_default();
        if status.as_deref() != Some("pending") {
            let prior = meta(db, &cursor_key(id))?;
            if !native
                && has_facts(db, &s)?
                && (s.records > 0 || prior.is_none())
                && let Some(cp) = python_cursor(db, &s)?
            {
                put(db, &cursor_key(id), &serde_json::to_string(&cp)?)?;
                result = settle::status(db, id)?;
            }
            if result.0 == "pending" && old.is_some() {
                resume = prior.unwrap_or_default();
            }
        }
        if let Some(prior) = status {
            if result.0 == "pending" && prior != "pending" {
                work.prior.insert(id, (prior, reason.unwrap_or_default()));
            }
        } else {
            work.discovered = true
        }
        db.prepare_cached("INSERT INTO speed_recovery(generation_id,target_offset,status,reason,served,latest_us,checkpoint_json)
            VALUES (?,?,?,?,?,?,?) ON CONFLICT(generation_id) DO UPDATE SET target_offset=excluded.target_offset,
            status=excluded.status, reason=excluded.reason, latest_us=excluded.latest_us, checkpoint_json=excluded.checkpoint_json")?
            .execute(params![id,s.size as i64,result.0,result.1,served,latest,resume])?;
    }
    put(
        db,
        "speed_inventory_phase",
        &phase.saturating_add(1).to_string(),
    )?;
    Ok(work)
}

pub struct Job {
    pub source: Source,
    pub checkpoint: String,
    pub native: bool,
    pub legacy: bool,
}

pub fn pending(db: &Connection) -> Result<Vec<Job>> {
    let mut stmt=db.prepare_cached("SELECT g.generation_id,r.checkpoint_json,
        EXISTS(SELECT 1 FROM schema_meta WHERE key='native-language-v1:'||s.source_key),
        EXISTS(SELECT 1 FROM parser_checkpoints WHERE file_key=s.source_key)
        FROM speed_recovery r JOIN ledger_generations g USING(generation_id) JOIN ledger_sources s USING(source_id)
        WHERE g.status='trusted' AND r.status='pending' AND r.target_offset=g.captured_size
        ORDER BY r.served,r.latest_us DESC,g.generation_id DESC LIMIT 128")?;
    let mut rows = stmt.query([])?;
    let mut jobs = vec![];
    while let Some(r) = rows.next()? {
        if let Some(source) = source(db, r.get(0)?)? {
            jobs.push(Job {
                source,
                checkpoint: r.get(1)?,
                native: r.get(2)?,
                legacy: !r.get::<_, bool>(2)? && r.get::<_, bool>(3)?,
            })
        }
    }
    Ok(jobs)
}

pub fn opening_gap(db: &Connection, s: &Source) -> Result<bool> {
    let state: Option<String> = db
        .prepare_cached("SELECT state_json FROM parser_checkpoints WHERE file_key=?")?
        .query_row([&s.key], |r| r.get(0))
        .optional()?;
    Ok(state
        .and_then(|v| serde_json::from_str::<Value>(&v).ok())
        .is_some_and(|v| v["history_gap_ordinal"].is_u64()))
}
