//! Sound history is optional work. The caller holds the collector and
//! refresh leases, but no capture, quota probe or inventory pass is started.
use super::{
    coverage::Covered,
    recovery::{Queue, eligible},
    window::{self, OVERLAP},
};
use crate::{
    checkpoint::{self, Saved},
    inventory::{Physical, Source, Stamp},
    project, schedule,
};
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension};
use std::{collections::BTreeSet, path::Path};

const BLOCK: u64 = 8 << 20;
const MAX_PASS: u64 = 64 << 20;

fn source(home: &Path, saved: &Saved) -> Option<Source> {
    let path = Path::new(&saved.path);
    let (dir, storage) = [("sessions", "active"), ("archived_sessions", "archived")]
        .into_iter()
        .map(|(folder, storage)| (home.join(folder), storage))
        .find(|(root, _)| path.starts_with(root))?;
    // Never grant filesystem authority to a database path. Fail closed on
    // aliases, non-regular files and any component outside the rollout root.
    if path.extension()? != "jsonl" || project::checked(home, path)? != path {
        return None;
    }
    let stamp = Stamp::path(path, &path.symlink_metadata().ok()?).ok()?;
    Some(Source {
        stamp,
        path: path.to_owned(),
        dir,
        storage,
        id: Physical::parse(path),
        compressed: None,
        project_root: home.to_owned(),
    })
}

fn candidate(
    db: &Connection,
    home: &Path,
    covered: &Covered,
    id: i64,
    end: u64,
) -> Result<Option<(Saved, Source)>> {
    let key: Option<String> = db
        .query_row(
            "SELECT s.source_key FROM ledger_sources s JOIN ledger_generations g USING(source_id)
        WHERE g.generation_id=? AND g.status='trusted' AND s.is_missing=0 AND s.is_stale=0",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    let Some(key) = key else { return Ok(None) };
    let Some(p) = checkpoint::selected(db, &key)? else {
        return Ok(None);
    };
    // Unfinished parser work, conflicting replicas, recovery gaps and
    // foreign writes need the foreground inventory before we can continue.
    if p.generation != Some(id)
        || end == 0
        || end > p.guards.offset
        || !covered.includes(&p)
        || !p
            .receipt
            .as_ref()
            .is_some_and(|r| !r.more && r.members.len() == 1)
        || p.state
            .as_ref()
            .is_some_and(|s| s.history_gap_ordinal.is_some())
    {
        return Ok(None);
    }
    let Some(s) = source(home, &p).filter(|s| eligible(&p, s)) else {
        return Ok(None);
    };
    Ok(Some((p, s)))
}

/// Continue a committed 3.1.3 reverse cursor. Return true only if useful
/// progress was committed and more work remains. Unavailable rows are left
/// for the next real inventory, never put on a perpetual idle retry loop.
pub fn resume_audio(
    db: &mut Connection,
    home: &Path,
    budget: u64,
    should_yield: &dyn Fn() -> bool,
) -> Result<bool> {
    if budget <= 2 * OVERLAP || should_yield() {
        return Ok(false);
    }
    let home = std::path::absolute(home)?;
    let mut remaining = budget.min(MAX_PASS);
    let mut rejected = BTreeSet::new();
    // A changing log must not block unrelated files. Drop all speculative
    // evidence from that source and charge even failed reads to this pass.
    while remaining > 2 * OVERLAP && rejected.len() < 8 {
        match advance(db, &home, &mut remaining, &rejected, should_yield)? {
            Attempt::Finished(more) => return Ok(more),
            Attempt::Unavailable(id) => {
                rejected.insert(id);
            }
        }
    }
    Ok(false)
}

enum Attempt {
    Finished(bool),
    Unavailable(i64),
}

fn advance(
    db: &mut Connection,
    home: &Path,
    remaining: &mut u64,
    rejected: &BTreeSet<i64>,
    should_yield: &dyn Fn() -> bool,
) -> Result<Attempt> {
    use Attempt::{Finished, Unavailable};
    // A deferred transaction pins the queue, language proof and destinations
    // together, without acquiring the SQLite writer during a negative scan.
    let tx = db.transaction()?;
    if !usage_ledger::audio::available(&tx)? {
        return Ok(Finished(false));
    }
    let (mut queue, consistent) = Queue::load(&tx, true)?;
    if !consistent || queue.pending.is_empty() {
        return Ok(Finished(false));
    }
    let Some(covered) = Covered::load(&tx)? else {
        return Ok(Finished(false));
    };
    for _ in 0..queue.pending.len() {
        if should_yield() {
            return Ok(Finished(false));
        }
        let Some((id, mut end)) = queue.pending.pop_front() else {
            break;
        };
        if rejected.contains(&id) {
            queue.pending.push_back((id, end));
            continue;
        }
        let Some((saved, s)) = candidate(&tx, home, &covered, id, end)? else {
            queue.pending.push_back((id, end));
            continue;
        };
        let mut changed = false;
        let guards = schedule::guard_bytes(saved.guards.offset);
        if *remaining <= 2 * OVERLAP + guards {
            queue.pending.push_back((id, end));
            continue;
        }
        end = queue.resume_at(id, end, &saved);
        while end > 0 && *remaining > 2 * OVERLAP + guards {
            if should_yield() {
                return Ok(Finished(false));
            }
            let low = end.saturating_sub((*remaining).min(BLOCK) - guards - OVERLAP - 1);
            let mut bytes = 0;
            let result = window::read(&s, &saved, low, end, &mut bytes, queue.needs_anchor(id));
            *remaining -= bytes;
            let Ok(window) = result else {
                return Ok(Unavailable(id));
            };
            if should_yield() {
                return Ok(Finished(false));
            }
            changed |= queue.apply(&tx, id, &saved.session, low, window)?;
            end = low;
        }
        if end > 0 {
            queue.pending.push_back((id, end));
        }
        if should_yield() {
            return Ok(Finished(false));
        }
        changed |= queue.save(&tx)?;
        if changed {
            usage_ledger::advance(&tx)?;
        }
        if s.stable().is_err() {
            return Ok(Unavailable(id));
        }
        tx.commit()?;
        return Ok(Finished(!queue.pending.is_empty()));
    }
    Ok(Finished(false))
}
