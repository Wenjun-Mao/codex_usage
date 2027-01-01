//! The Python writer used to discard transition candidates on removal
//! without clearing the checkpoint count. Recreate only a provable whole
//! prefix; never pad a partial cache or borrow counters from the new tail.
use super::Install;
use crate::{
    checkpoint::{self, INVALID, Saved},
    parser::Parsed,
};
use anyhow::{Context, Result, ensure};
use rusqlite::Connection;
use serde_json::json;

pub(crate) const CONFLICT: &str =
    "stale append checkpoint: returned source disagrees with retained accounting";

pub(crate) fn eligible(db: &Connection, key: &str, p: &Saved) -> Result<bool> {
    if !(p.legacy || p.valid)
        || !p.bound
        || p.protected
        || p.pending
        || p.receipt.is_some()
        || p.generation.is_none()
        || p.session != key
        || p.count <= 0
        || p.candidates <= 0
        || p.guards.offset == 0
    {
        return Ok(false);
    }
    // The final Python writer also persisted page fields, but its timing
    // cursor and missing session metadata distinguish this case. Reject
    // native receipts even if their contents could not be decoded.
    let released = p.valid
        && p.state.as_ref().is_some_and(|s| {
            s.speed_state["version"] == 1
                && s.root().history_base.is_none()
                && s.root().history_mode.is_empty()
        });
    if !p.legacy && !released {
        return Ok(false);
    }
    Ok(db
        .prepare_cached(
            "select 1 from parser_checkpoints where file_key=?1
        and exists(select 1 from session_metadata where file_key=?1 and session_id=?1
            and is_missing=1 and file_path=?3)
        and not exists(select 1 from schema_meta where key='native-language-v1:'||?1)
        and (?4 or (json_type(state_json,'$.history_dependencies') is null
        and json_type(state_json,'$.history_boundary_digest') is null
        and json_type(state_json,'$.root_metadata.history_mode') is null
        and json_type(state_json,'$.metadata.history_mode') is null))
        and json_extract(state_json,'$.root_metadata.session_id')=?1
        and json_extract(state_json,'$.row_drain')='{}'
        and not exists(select 1 from transition_candidates where file_key=?1)
        and not exists(select 1 from schema_meta where key='native-upgrade:'||?1 and value!=?2)",
        )?
        .exists((key, &p.digest, &p.path, released))?)
}

pub(super) fn verify_prefix(
    db: &Connection,
    key: &str,
    p: &Saved,
    install: &Install,
    parsed: &Parsed,
) -> Result<()> {
    ensure!(
        parsed.guards == p.guards && parsed.state.row_drain == json!({}),
        INVALID
    );
    let raw: String = db.query_row(
        "select state_json from parser_checkpoints where file_key=?",
        [key],
        |row| row.get(0),
    )?;
    let state: serde_json::Value = serde_json::from_str(&raw).context(INVALID)?;
    let previous: Option<crate::counters::Usage> =
        serde_json::from_value(state.get("previous_usage").context(INVALID)?.clone())
            .context(INVALID)?;
    ensure!(previous == parsed.state.previous_usage, INVALID);
    let mut events = parsed.records.len();
    let mut candidates = parsed.candidates.len();
    let records = install
        .chunks(db)
        .flat_map(|chunk| match chunk {
            Ok(c) => {
                events += c.records.len();
                candidates += c.candidates.len();
                c.records.into_iter().map(Ok).collect::<Vec<_>>()
            }
            Err(e) => vec![Err(e)],
        })
        .chain(parsed.records.iter().cloned().map(Ok));
    checkpoint::verify_exact_prefix(db, key, records)?;
    ensure!(
        i64::try_from(events)? == p.count && i64::try_from(candidates)? == p.candidates,
        INVALID
    );
    Ok(())
}
