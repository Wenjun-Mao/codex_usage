//! The ordinary atomic generation swap, with extra archive overlap checks.
use super::{Pending, Replay};
use crate::{
    checkpoint::{self, INVALID, Saved},
    events::Dimensions,
    history::History,
    invalidate,
    parser::Parsed,
    plan::{self, Work},
    schedule::Schedule,
    stage, state,
    store::Store,
};
use anyhow::{Context, Result, ensure};
use chrono::Utc;
use rusqlite::{Connection, params};
use std::collections::HashSet;

fn additions(db: &Connection, key: &str, old: &Saved, parsed: &Parsed) -> Result<usize> {
    let records = &parsed.records;
    let count = usize::try_from(old.count)?;
    let shift = checkpoint::verify_restoration(db, key, records.iter().cloned().map(Ok))?;
    ensure!(records.len() >= count + shift, INVALID);
    let mut overlap = db.prepare_cached(
        "select 1 from ledger_usage_events e join ledger_generations g using(generation_id)
         where e.timestamp_us=? and g.status='trusted' and e.input_tokens=? and e.cached_input_tokens=?
         and e.cache_write_input_tokens=? and e.output_tokens=? and e.reasoning_output_tokens=?
         and e.total_tokens=? limit 1",
    )?;
    let mut seen = HashSet::new();
    for r in records[..shift].iter().chain(&records[count + shift..]) {
        let t = r.time.timestamp_micros();
        let [a, b, c, d, e, f] = r.usage.array();
        ensure!(
            seen.insert((t, r.usage.array())) && !overlap.exists(params![t, a, b, c, d, e, f])?,
            "archive overlap"
        );
    }
    Ok(records.len() - count)
}

pub(super) fn publish(
    db: &Connection,
    pending: &Pending,
    replay: Replay,
    parsed: Parsed,
) -> Result<usize> {
    let key = &pending.key;
    let inventory = &replay.inventory;
    let source = &inventory.files[0];
    let all = checkpoint::load(db)?;
    let old = all.get(key).context(INVALID)?;
    ensure!(
        old.generation == pending.generation
            && old.path == source.name()
            && old.pending == pending.invalidated
            && invalidate::epoch(db, key)? == pending.epoch
            && (!old.pending || old.generation.is_some())
            && old
                .state
                .as_ref()
                .is_none_or(|s| s.rebound_ordinal.is_none())
            && (old.generation.is_some() || !old.protected || old.retry_thread),
        INVALID
    );
    ensure!(
        db.prepare_cached(
            "select 1 from ledger_sources where source_id=? and source_key=? and path=?
         and is_stale=1 and stale_reason=?",
        )?
        .exists((pending.id, key, &old.path, &pending.reason))?,
        INVALID
    );

    let mut history = History::new(inventory);
    history.archive = Some(&replay.opening);
    let groups = plan::groups(db, &all, &mut history, &Schedule::load(db)?, &[])?;
    let group = groups.get(key).context(INVALID)?;
    ensure!(
        group.issue.is_none() && !group.partial_header && group.files == [0],
        INVALID
    );
    let n = additions(db, key, old, &parsed)?;
    let work = if old.generation.is_some() {
        stage::prepare(db, key, group, old, &mut history, Some(parsed))?.context(INVALID)?
    } else {
        ensure!(
            n > 0 && checkpoint::valid_owner(&parsed.state, key, source.id.as_ref()),
            INVALID
        );
        Work {
            stage: None,
            parsed,
            append: false,
            replace: true,
        }
    };
    let store = Store {
        db,
        now: state::iso(Utc::now()),
    };
    let target = if let Some(stage) = &work.stage {
        stage.retire(&store, key, old, &work.parsed)?;
        stage.target.clone()
    } else {
        key.clone()
    };
    let job = store.publish(&target, source, group, Some(old), work)?;
    let generation = job.generation;
    Dimensions::default().materialize(db, job)?;
    if source.compressed.is_some() {
        // The path in the ledger is still the original .jsonl. Storage,
        // timing and image scanners must not treat it as a restored file.
        store.missing(&target)?;
    }
    if let Some(previous) = old.generation {
        invalidate::descendants(db, &[source.name()], &target)?;
        stage::verify_installs(db, &[(target.clone(), generation, previous)])?;
    } else {
        let current = checkpoint::load(db)?;
        let saved = current.get(&target).context(INVALID)?;
        ensure!(
            saved.generation == Some(generation) && saved.guards.offset == source.stamp.size,
            INVALID
        );
        checkpoint::verify(db, &target, saved, true)?;
    }
    replay.timing.publish(db, &target, generation)?;
    crate::audio::mark_replay(db, old.generation, generation)?;
    usage_ledger::advance(db)?;
    for s in &pending.chain.pins {
        s.stable()?;
    }
    source.stable()?;
    Ok(n)
}
