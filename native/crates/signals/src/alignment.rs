//! Upgrade only the affected timing suffix. Neither the language checkpoint
//! nor the monetary revision belongs to this recovery path.
use crate::{
    inventory::{self, Job, Schedule},
    settle,
    source::{Cursor, Source},
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;
use sha2::{Digest, Sha256};

const INTERRUPTED: &str = "incomplete_output_projection";

fn interrupted(cp: &Cursor) -> bool {
    cp.replay.is_none()
        && cp.state_json.contains(INTERRUPTED)
        && serde_json::from_str::<Value>(&cp.state_json).is_ok_and(|state| {
            state["speed_state"]["reason"] == INTERRUPTED
                && state["row_drain"].as_object().is_some_and(|m| m.is_empty())
        })
}

// v3.1.0 left the most recent *successful* signal cursor in ledger_meta
// even after marking a later capture terminal. No mismatch fact need exist:
// a single lost counter leaves an empty suffix. Don't scan historical facts.
pub fn queue(db: &Connection, work: &mut Schedule) -> Result<()> {
    let mut stmt = db.prepare_cached(
        "SELECT g.generation_id,c.value,r.reason
         FROM speed_recovery r JOIN ledger_generations g USING(generation_id)
         JOIN ledger_sources s USING(source_id)
         JOIN ledger_meta c ON c.key='native-signals-v1:'||g.generation_id
         WHERE g.status='trusted' AND NOT s.is_missing AND r.target_offset=g.captured_size
           AND r.status='unmeasurable' AND r.reason='unverifiable_or_oversize_source'
           AND r.checkpoint_json!=c.value AND instr(c.value,?)>0
         ORDER BY r.served LIMIT 128",
    )?;
    let entries = stmt
        .query_map([INTERRUPTED], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, raw, reason) in entries {
        if serde_json::from_str::<Cursor>(&raw).is_ok_and(|cp| interrupted(&cp)) {
            db.prepare_cached(
                "UPDATE speed_recovery SET status='pending',reason='',checkpoint_json=?
                WHERE generation_id=?",
            )?
            .execute((&raw, id))?;
            work.prior.insert(id, ("unmeasurable".into(), reason));
        }
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Ordinary,
    Rebuild,
    Replay,
}

pub fn checkpoint(db: &Connection, job: &Job) -> Result<(Mode, String)> {
    let prior = inventory::meta(db, &inventory::cursor_key(job.source.generation))?;
    if let Some(raw) = prior
        && let Ok(cp) = serde_json::from_str::<Cursor>(&raw)
    {
        // A later pending checkpoint can already be one event behind.
        if interrupted(&cp) {
            return Ok((Mode::Rebuild, raw));
        }
        if cp.replay.is_some() {
            // Each verified replay slice updates both checkpoints in one
            // transaction. The durable one also survives failed attempts.
            return Ok((Mode::Replay, raw));
        }
    }
    Ok((Mode::Ordinary, job.checkpoint.clone()))
}

pub fn seal(s: &Source, cp: &mut Cursor) -> Result<()> {
    cp.replay = None;
    let data = serde_json::to_vec(&(s.generation, &s.key, &*cp))?;
    cp.replay = Some(hex::encode(Sha256::digest(data)));
    Ok(())
}

pub fn verify(s: &Source, cp: Option<&Cursor>, mode: Mode) -> Result<()> {
    if mode == Mode::Ordinary {
        ensure!(
            cp.is_none_or(|c| c.replay.is_none()),
            "missing repair anchor"
        );
    } else if mode == Mode::Replay {
        let cp = cp.context("missing repair checkpoint")?;
        let mut checked = cp.clone();
        seal(s, &mut checked)?;
        ensure!(
            checked.replay == cp.replay,
            "interrupted repair checkpoint changed"
        );
    }
    Ok(())
}

pub fn preceding(db: &Connection, s: &Source, cp: &Cursor) -> Result<Option<String>> {
    Ok(db
        .prepare_cached(
            "SELECT e.timestamp FROM ledger_usage_events e
         WHERE e.generation_id=? AND e.source_record_index=? AND e.task_id=?",
        )?
        .query_row(
            params![
                s.generation,
                cp.next_record_index.saturating_sub(1),
                cp.session_id
            ],
            |r| r.get(0),
        )
        .optional()?)
}

pub fn retract(db: &Connection, s: &Source, cp: &Cursor, ids: &mut settle::Ids) -> Result<()> {
    let first = cp.next_record_index;
    // Include dangling winners as well as losers: old recovery may have
    // stopped after cache publication or have no remaining fact for an ID.
    let mut stmt = db.prepare_cached(
        "SELECT response_id FROM ledger_speed_facts WHERE generation_id=?1 AND record_index>=?2
         UNION ALL SELECT response_id FROM ledger_speed_identities
          WHERE generation_id=?1 AND record_index>=?2",
    )?;
    for row in stmt.query_map((s.generation, first), |r| r.get::<_, String>(0))? {
        ids.insert(row?);
    }
    db.execute(
        "DELETE FROM ledger_speed_facts WHERE generation_id=? AND record_index>=?",
        params![s.generation, first],
    )?;
    // Tool evidence has no record index. Keep earlier and late-arriving
    // overlaps; replay inserts the same intervals and turns idempotently.
    db.execute(
        "DELETE FROM speed_cache_facts WHERE file_key=? AND record_index>=?",
        params![s.key, first],
    )?;
    Ok(())
}
