use crate::encoding::{dump, text};
use crate::timing::Evidence;
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

mod overlap;

pub type Ids = BTreeSet<String>;

pub fn touch(db: &Connection) -> Result<()> {
    db.execute_batch(
        "UPDATE ledger_meta SET value=CAST(value AS INTEGER)+1 WHERE key='speed_revision';
        DELETE FROM speed_report_cache; DELETE FROM speed_html_cache;",
    )?;
    Ok(())
}

pub fn cache(db: &Connection, key: &str, evidence: &Evidence) -> Result<()> {
    let mut insert = db.prepare_cached(
        "INSERT INTO speed_cache_facts VALUES (?1,?2,?3,?4,?5,1)
        ON CONFLICT(file_key, record_index) DO UPDATE SET evidence_json=excluded.evidence_json,
        start_ms=excluded.start_ms, end_ms=excluded.end_ms, dirty=1
        WHERE speed_cache_facts.evidence_json!=excluded.evidence_json",
    )?;
    for fact in &evidence.facts {
        insert.execute(params![
            key,
            fact["record_index"].as_i64(),
            dump(fact, false),
            fact["start_ms"].as_f64(),
            fact["end_ms"].as_f64()
        ])?;
    }
    for &(a, b) in &evidence.tools {
        if db
            .prepare_cached("INSERT OR IGNORE INTO speed_cache_tools VALUES (?,?,?)")?
            .execute(params![key, a, b])?
            > 0
        {
            db.prepare_cached(
                "UPDATE speed_cache_facts SET dirty=1 WHERE file_key=? AND end_ms>? AND start_ms<?",
            )?
            .execute(params![key, a, if a == b { a + 0.001 } else { b }])?;
        }
    }
    for turn in &evidence.uncertain {
        if db
            .prepare_cached("INSERT OR IGNORE INTO speed_cache_uncertain_tools VALUES (?,?)")?
            .execute(params![key, turn])?
            > 0
        {
            db.prepare_cached("UPDATE speed_cache_facts SET dirty=1 WHERE file_key=? AND json_extract(evidence_json,'$.turn_id')=?")?.execute(params![key,turn])?;
        }
    }
    Ok(())
}

fn signature(fact: &mut Value) -> String {
    for k in ["task_id", "record_index", "cli_version", "effort"] {
        if let Some(obj) = fact.as_object_mut() {
            obj.remove(k);
        }
    }
    hex::encode(Sha256::digest(dump(fact, false).as_bytes()))
}

fn agrees(fact: &Value, r: &Row<'_>) -> Result<bool> {
    let mut matched = fact["record_index"] == r.get::<_, i64>(0)? && fact["metric_version"] == 1;
    for (i, k) in ["timestamp", "task_id", "turn_id", "model"]
        .into_iter()
        .enumerate()
    {
        matched &= fact[k] == r.get_ref(i + 3)?.as_str()?;
    }
    for i in 0..6 {
        matched &= fact["usage"][i] == r.get::<_, i64>(i + 7)?
    }
    Ok(matched)
}

// During repair never let a shifted slice become the next resume point,
// even when every individual fact would have been excluded at publication.
pub fn aligned(db: &Connection, generation: i64, start: i64, evidence: &Evidence) -> Result<bool> {
    if evidence.facts.is_empty() {
        return Ok(true);
    }
    let mut stmt = db.prepare_cached(
        "SELECT e.source_record_index,c.effort,e.timestamp_us,e.timestamp,e.task_id,e.turn_id,m.model_key,
            e.input_tokens,e.cached_input_tokens,e.cache_write_input_tokens,
            e.output_tokens,e.reasoning_output_tokens,e.total_tokens
         FROM ledger_usage_events e JOIN ledger_models m USING(model_id) JOIN ledger_contexts c USING(context_id)
         WHERE e.generation_id=? AND e.source_record_index>=?
         ORDER BY e.source_record_index LIMIT ?")?;
    let mut rows = stmt.query(params![
        generation,
        start,
        i64::try_from(evidence.facts.len())?
    ])?;
    for fact in &evidence.facts {
        let Some(r) = rows.next()? else {
            return Ok(false);
        };
        if !agrees(fact, r)?
            || fact["effort"] != r.get_ref(1)?.as_str()?
            || crate::encoding::time(&fact["timestamp"]).map(|t| t.timestamp_micros())
                != Some(r.get(2)?)
        {
            return Ok(false);
        }
    }
    Ok(true)
}

pub fn publish(db: &Connection, key: &str, generation: i64, ids: &mut Ids) -> Result<bool> {
    let mut stmt=db.prepare_cached("SELECT f.record_index,f.evidence_json,e.timestamp_us,
            e.timestamp,e.task_id,e.turn_id,m.model_key,e.input_tokens,e.cached_input_tokens,
            e.cache_write_input_tokens,e.output_tokens,e.reasoning_output_tokens,e.total_tokens,
            l.evidence_json,l.response_id
        FROM speed_cache_facts f JOIN ledger_usage_events e ON e.generation_id=? AND e.source_record_index=f.record_index
        JOIN ledger_models m USING(model_id)
        LEFT JOIN ledger_speed_facts l ON l.generation_id=e.generation_id AND l.record_index=f.record_index
        WHERE f.file_key=? AND f.dirty=1")?;
    let mut rows = stmt.query(params![generation, key])?;
    let mut uncertain = db.prepare_cached(
        "SELECT EXISTS(SELECT 1 FROM speed_cache_uncertain_tools WHERE file_key=? AND turn_id=?)",
    )?;
    let mut tools = overlap::Tools::new(db, key)?;
    let mut insert =
        db.prepare_cached("INSERT OR REPLACE INTO ledger_speed_facts VALUES (?,?,?,?,?,?,?)")?;
    let mut changed = false;
    while let Some(r) = rows.next()? {
        let index = r.get::<_, i64>(0)?;
        let mut fact: Value = serde_json::from_str(r.get_ref(1)?.as_str()?)?;
        let response = text(&fact["response_id"]).to_owned();
        if !agrees(&fact, r)? {
            fact["reason"] = json!("trusted_event_mismatch")
        } else if fact["reason"] == "" {
            if uncertain.query_row(params![key, text(&fact["turn_id"])], |r| {
                r.get::<_, bool>(0)
            })? {
                fact["reason"] = json!("missing_tool_interval")
            } else if tools.overlaps(fact["start_ms"].as_f64(), fact["end_ms"].as_f64())? {
                fact["reason"] = json!("tool_execution_overlap")
            }
        }
        let encoded = dump(&fact, true);
        if r.get::<_, Option<String>>(13)?.as_ref() == Some(&encoded) {
            continue;
        }
        if let Some(old) = r.get::<_, Option<String>>(14)? {
            ids.insert(old);
        }
        let signature = signature(&mut fact);
        insert.execute(params![
            generation,
            index,
            response,
            r.get::<_, i64>(2)?,
            encoded,
            signature,
            text(&fact["reason"])
        ])?;
        changed = true;
        ids.insert(response);
    }
    db.execute(
        "UPDATE speed_cache_facts SET dirty=0 WHERE file_key=? AND dirty=1",
        [key],
    )?;
    db.execute("DELETE FROM speed_cache_dirty WHERE file_key=?", [key])?;
    Ok(changed)
}

pub fn affected(db: &Connection, generation: i64, ids: &mut Ids) -> Result<()> {
    let mut stmt = db.prepare_cached(
        "SELECT response_id FROM ledger_speed_facts WHERE generation_id=? AND response_id!=''",
    )?;
    for row in stmt.query_map([generation], |r| r.get::<_, String>(0))? {
        ids.insert(row?);
    }
    Ok(())
}

pub fn resolve(db: &Connection, ids: Ids) -> Result<()> {
    let mut group = db.prepare_cached(
        "SELECT f.generation_id,f.record_index,f.signature FROM ledger_speed_facts f
        JOIN ledger_generations g USING(generation_id) WHERE f.response_id=? AND g.status='trusted'
        ORDER BY f.generation_id,f.record_index",
    )?;
    let mut write =
        db.prepare_cached("INSERT OR REPLACE INTO ledger_speed_identities VALUES (?,?,?,?)")?;
    for id in ids.into_iter().filter(|id| !id.is_empty()) {
        let mut rows = group.query([&id])?;
        if let Some(first) = rows.next()? {
            let g: i64 = first.get(0)?;
            let i: i64 = first.get(1)?;
            let s: String = first.get(2)?;
            let mut conflict = false;
            while let Some(row) = rows.next()? {
                if s != row.get_ref(2)?.as_str()? {
                    conflict = true;
                    break;
                }
            }
            write.execute(params![id, g, i, conflict])?;
        } else {
            db.execute(
                "DELETE FROM ledger_speed_identities WHERE response_id=?",
                [&id],
            )?;
        }
    }
    Ok(())
}

pub fn status(db: &Connection, generation: i64) -> Result<(&'static str, &'static str)> {
    let usable = db
        .prepare_cached(
            "SELECT 1 FROM ledger_speed_facts WHERE generation_id=? AND reason='' LIMIT 1",
        )?
        .query_row([generation], |_| Ok(()))
        .optional()?
        .is_some();
    Ok(if usable {
        ("complete", "")
    } else {
        ("unmeasurable", "no_usable_timing")
    })
}
