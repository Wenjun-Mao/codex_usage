use crate::{
    checkpoint::{STALE, Saved},
    counters::Usage,
    inventory::{Source, Windows},
    parser::model,
    state::{Metadata, State},
};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::Connection;
use serde_json::Value;

pub fn rebind(
    db: &Connection,
    key: &str,
    old: &Saved,
    s: &Source,
    windows: &Windows,
    state: &mut State,
) -> Result<()> {
    let m = state.root();
    ensure!(
        old.path == s.name()
            && !old.missing
            && s.storage == "active"
            && old.count != 0
            && m.history_base.is_some()
            && !state.history_baseline_pending
            && !state.root_inline_replay_possible
            && state.metadata == *m
            && state.row_drain.as_object().is_some_and(|a| a.is_empty())
            && state.previous_usage.is_some(),
        STALE
    );
    let first = windows
        .head
        .split_inclusive(|c| *c == b'\n')
        .next()
        .context(STALE)?;
    ensure!(first.ends_with(b"\n"), STALE);
    let header: Value = serde_json::from_slice(first).context(STALE)?;
    ensure!(
        header["type"] == "session_meta" && Metadata::parse(&header, s)? == *m,
        STALE
    );
    ensure!(windows.tail.ends_with(b"\n"), STALE);
    let mut lines = windows.tail.split_inclusive(|c| *c == b'\n');
    if old.guards.offset > windows.tail.len() as u64 {
        lines.next();
    }
    let mut next = None;
    let mut last = None;
    let mut turn = String::new();
    let mut current = String::new();
    for line in lines.rev() {
        let row: Value = serde_json::from_slice(line).context(STALE)?;
        ensure!(
            row["type"] != "compacted" && row["type"] != "session_meta",
            STALE
        );
        let ord = row["ordinal"].as_u64().context(STALE)?;
        ensure!(
            ord > m.history_ordinal.context(STALE)? && next.is_none_or(|n| ord < n),
            STALE
        );
        last.get_or_insert(ord);
        next = Some(ord);
        let p = &row["payload"];
        if row["type"] == "turn_context" {
            if current.is_empty() {
                current = model(p).into()
            }
            if turn.is_empty() {
                turn = p["turn_id"].as_str().unwrap_or("").into()
            }
        }
        if row["type"] != "event_msg" {
            continue;
        }
        if p["type"] == "task_started" && turn.is_empty() {
            turn = p["turn_id"].as_str().unwrap_or("").into()
        }
        let raw = &p["info"]["total_token_usage"];
        if p["type"] != "token_count" || raw.is_null() {
            continue;
        }
        ensure!(
            state.history_gap_ordinal.is_none_or(|g| g == ord)
                && Usage::verified(raw) == state.previous_usage
                && state.rebound_ordinal <= last,
            STALE
        );
        let (prior_model, prior_turn): (String, String) = db.query_row(
            "select model,turn_id from usage_records where file_key=? and record_index=?",
            (key, old.count - 1),
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if current.is_empty() {
            current = prior_model
        }
        if turn.is_empty() {
            turn = prior_turn
        }
        ensure!(
            current == state.current_model && turn == state.current_turn_id,
            STALE
        );
        state.rebound_ordinal = last;
        return Ok(());
    }
    bail!(STALE)
}
