//! One upgrade pass over previously committed prefixes. Seek backwards so a
//! new Sound call on an old multi-GB thread is found before its older turns.
//! A checkpoint holds only IDs, offsets and sanitized candidates, never log text.
use super::{
    boundary::{Anchor, Pending},
    coverage::{Covered, LAUNCH_NS},
    receipt::{Fact, possible},
};
use crate::{
    checkpoint::{Catalog, Saved},
    history::History,
    inventory::{Source, read_at},
    plan::Group,
    schedule::{self, guard_bytes},
};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

const COVERAGE: &str = "audio_coverage_v1";
const QUEUE: &str = "native-sound-recovery-v1";
const OVERLAP: u64 = 512 * 1024;
const SLICE: u64 = 16 << 20;

#[derive(Default, Deserialize, Serialize)]
struct Queue {
    pending: VecDeque<(i64, u64)>,
    #[serde(default)]
    retried: BTreeSet<i64>,
    #[serde(default)]
    waiting: BTreeMap<i64, Vec<Pending>>,
    partial: bool,
}

impl Queue {
    fn enqueue(&mut self, old: &Catalog, covered: Option<&Covered>) {
        let mut candidates: Vec<_> = old
            .values()
            .filter(|s| s.mtime >= LAUNCH_NS && s.guards.offset > 0)
            .filter(|s| !covered.is_some_and(|seen| seen.includes(s)))
            .filter_map(|s| Some((s.mtime, s.generation?, s.guards.offset)))
            .collect();
        if candidates.is_empty() {
            return;
        }
        candidates.sort_unstable_by(|a, b| b.cmp(a));
        let changed: BTreeSet<_> = candidates.iter().map(|t| t.1).collect();
        self.pending.retain(|(id, _)| !changed.contains(id));
        for (_, id, end) in candidates {
            self.retried.remove(&id);
            self.waiting.remove(&id);
            self.pending.push_back((id, end));
        }
    }

    fn retry(&mut self, id: i64, end: u64) {
        if self.retried.insert(id) {
            self.pending.push_back((id, end));
        } else {
            self.waiting.remove(&id);
            self.partial = true;
        }
    }

    fn status(&self) -> &'static str {
        if !self.pending.is_empty() {
            "pending"
        } else if self.partial {
            "partial"
        } else {
            "complete"
        }
    }
}

fn eligible(p: &Saved, s: &Source) -> bool {
    p.valid
        && p.bound
        && !p.missing
        && !p.pending
        && !p.protected
        && !p.legacy
        && p.state.as_ref().is_some_and(|s| {
            s.root_session_id == p.session
                && s.metadata.session_id == p.session
                && !(s.root_session_is_fork && s.root_inline_replay_possible)
        })
        && p.error.is_empty()
        && p.path == s.name()
        && p.guards.offset <= s.stamp.size
        && p.inode == s.stamp.inode
        && p.device == s.stamp.device
        && p.receipt.as_ref().is_some_and(|r| {
            r.generation == p.generation
                && r.offset == p.guards.offset
                && r.state_digest == p.digest
                && r.members.iter().any(|(name, stamp)| {
                    name == s.name()
                        && (stamp == &s.stamp
                            || (s.stamp.size > stamp.size && stamp.size >= r.offset))
                })
        })
}

// Require full records, a verified old byte boundary and a stable descriptor.
// A record straddling two slices belongs to the slice containing its start.
struct Window {
    facts: Vec<(String, Fact, Option<bool>)>,
    last: Anchor,
}

fn read(s: &Source, p: &Saved, low: u64, end: u64, bytes: &mut u64) -> Result<Window> {
    let mut input = s.open()?;
    let n = p.guards.offset;
    ensure!(
        end <= n && input.windows(n, bytes)?.guards(n) == p.guards,
        "audio prefix changed"
    );
    let start = low.saturating_sub(1);
    let limit = (end + OVERLAP).min(n);
    let block = read_at(&mut input, start, limit - start, bytes)?;
    s.check(&input)?;
    let mut facts = Vec::new();
    let mut anchor = Anchor::Unknown;
    let mut pos = start;
    for row in block.split_inclusive(|c| *c == b'\n') {
        if pos >= end {
            break;
        }
        if pos >= low && (row.ends_with(b"\n") || limit == n) {
            anchor.observe(row);
            if possible(row)
                && let Some((turn, fact)) = Fact::read(row, &p.session)
            {
                let matched = anchor.matches(&turn);
                facts.push((turn, fact, matched));
            }
        }
        pos += row.len() as u64;
    }
    Ok(Window {
        facts,
        last: anchor,
    })
}

fn project(
    db: &Connection,
    generation: i64,
    owner: &str,
    turn: &str,
    opaque: &str,
) -> Result<Option<i64>> {
    let project = db
        .prepare_cached(
            "SELECT min(c.project_id),min(p.project_key),min(p.label)
         FROM ledger_usage_events u JOIN ledger_contexts c USING(context_id)
         JOIN ledger_projects p ON p.project_id=c.project_id
         JOIN ledger_generations g USING(generation_id)
         WHERE g.status='trusted' AND u.generation_id=? AND u.task_id=? AND u.turn_id=?
         HAVING min(c.project_id)=max(c.project_id)",
        )?
        .query_row(params![generation, owner, turn], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .optional()?;
    match project {
        Some((_, key, label)) if key == owner || label == owner => {
            Ok(Some(super::direct_project(db, super::unassigned(opaque))?))
        }
        _ => Ok(project.map(|(id, _, _)| id)),
    }
}

pub(crate) fn recover(
    db: &Connection,
    old: &Catalog,
    groups: &BTreeMap<String, Group>,
    h: &mut History<'_>,
    remaining: u64,
) -> Result<bool> {
    let installed = usage_ledger::audio::available(db)?;
    if !installed {
        usage_ledger::audio::install(db)?;
    }
    let initial = db
        .query_row(
            "SELECT value FROM ledger_meta WHERE key=?",
            [COVERAGE],
            |r| r.get::<_, String>(0),
        )
        .optional()?;
    let cursor = db
        .query_row("SELECT value FROM schema_meta WHERE key=?", [QUEUE], |r| {
            r.get::<_, String>(0)
        })
        .optional()?;
    let status = initial
        .as_deref()
        .and_then(|v| serde_json::from_str::<serde_json::Value>(v).ok());
    let status = status.as_ref().and_then(|m| m.get("status")?.as_str());
    let covered = Covered::load(db)?;
    let resumed = cursor
        .as_deref()
        .filter(|_| installed && status == Some("pending"))
        .and_then(|v| serde_json::from_str::<Queue>(v).ok())
        .filter(|q| !q.pending.is_empty());
    let consistent = installed
        && (resumed.is_some()
            || (matches!(status, Some("complete" | "partial")) && cursor.is_none()));
    let mut queue = resumed.unwrap_or_default();
    queue.partial |= status == Some("partial")
        || old
            .values()
            .any(|p| p.generation.is_some() && p.mtime < LAUNCH_NS);
    queue.enqueue(old, covered.as_ref().filter(|_| consistent));
    Covered::record(db)?;
    let mut changed = false;
    let mut budget = remaining.min(SLICE);
    let mut indexes = old
        .iter()
        .filter_map(|(k, p)| Some((p.generation?, (k, p))))
        .collect::<BTreeMap<_, _>>();
    for _ in 0..queue.pending.len().min(8) {
        let Some((id, end)) = queue.pending.pop_front() else {
            break;
        };
        let Some((key, p)) = indexes.remove(&id) else {
            queue.partial = true;
            continue;
        };
        let Some(g) = groups.get(key).filter(|g| {
            g.issue.is_none() && !g.stage && !h.held.contains(key) && !h.blocked.contains(key)
        }) else {
            queue.retry(id, end);
            continue;
        };
        let source = &h.inventory.files[g.files[0]];
        if !eligible(p, source) || end == 0 || end > p.guards.offset {
            queue.retry(id, end);
            continue;
        }
        let guards = guard_bytes(p.guards.offset);
        if h.extra + guards > schedule::EXTRA || budget <= 2 * OVERLAP {
            queue.pending.push_front((id, end));
            break;
        }
        let low = end.saturating_sub(budget - OVERLAP - 1);
        let cost = (end + OVERLAP).min(p.guards.offset) - low.saturating_sub(1);
        let before = h.bytes;
        let result = read(source, p, low, end, &mut h.bytes);
        budget -= cost;
        h.extra += guards.min(h.bytes - before);
        h.primary += (h.bytes - before).saturating_sub(guards);
        let Ok(window) = result else {
            // Never fail live capture for optional retrospective evidence.
            queue.retry(id, end);
            continue;
        };
        h.pins.insert(g.files[0]);
        queue.retried.remove(&id);
        let mut pending = queue.waiting.remove(&id).unwrap_or_default();
        let mut next = Vec::new();
        for candidate in pending.drain(..) {
            match window.last.pending(&candidate) {
                Some(true) => changed |= candidate.fact.write(db, id, candidate.project)?,
                None if low > 0 => next.push(candidate),
                _ => queue.partial = true,
            }
        }
        for (turn, fact, active) in window.facts {
            let Some(project_id) = project(db, id, &p.session, &turn, &fact.owner)? else {
                queue.partial = true;
                continue;
            };
            match active {
                Some(true) => changed |= fact.write(db, id, project_id)?,
                None if low > 0 && next.len() < 256 => {
                    next.push(Pending::new(&turn, fact, project_id))
                }
                _ => queue.partial = true,
            }
        }
        if !next.is_empty() {
            queue.waiting.insert(id, next);
        }
        if low > 0 {
            queue.pending.push_back((id, low));
        }
    }
    if queue.pending.is_empty() {
        db.execute("DELETE FROM schema_meta WHERE key=?", [QUEUE])?;
    } else {
        db.execute(
            "INSERT OR REPLACE INTO schema_meta VALUES(?,?)",
            (QUEUE, serde_json::to_string(&queue)?),
        )?;
    }
    let coverage = serde_json::json!({"status":queue.status()}).to_string();
    if initial.as_ref() != Some(&coverage) {
        db.execute(
            "INSERT OR REPLACE INTO ledger_meta VALUES(?,?)",
            (COVERAGE, coverage),
        )?;
        // Coverage changes affect a visible report only once it has audio.
        changed |= db
            .prepare("SELECT 1 FROM ledger_audio_events LIMIT 1")?
            .exists([])?;
    }
    Ok(changed)
}
