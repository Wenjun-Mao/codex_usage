//! One upgrade pass over previously committed prefixes. Seek backwards so a
//! new Sound call on an old multi-GB thread is found before its older turns.
//! A checkpoint holds only IDs, offsets and sanitized candidates, never log text.
use super::{
    boundary::Pending,
    coverage::{Covered, LAUNCH_NS},
    window::{self, OVERLAP, Window},
};
use crate::{
    checkpoint::{Catalog, Saved},
    history::History,
    inventory::{Source, WINDOW},
    plan::Group,
    schedule::{self, guard_bytes},
};
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

const COVERAGE: &str = "audio_coverage_v1";
const QUEUE: &str = "native-sound-recovery-v1";
const SLICE: u64 = 16 << 20;

#[derive(Default, Deserialize, Serialize)]
pub(super) struct Queue {
    pub(super) pending: VecDeque<(i64, u64)>,
    #[serde(default)]
    retried: BTreeSet<i64>,
    #[serde(default)]
    waiting: BTreeMap<i64, Vec<Pending>>,
    partial: bool,
    #[serde(skip)]
    initial: Option<String>,
}

impl Queue {
    fn enqueue(&mut self, old: &Catalog, covered: Option<&Covered>, revisit: bool) {
        let queued = revisit.then(|| {
            self.pending
                .iter()
                .map(|&(id, _)| id)
                .collect::<BTreeSet<_>>()
        });
        let mut candidates: Vec<_> = old
            .values()
            .filter(|s| s.mtime >= LAUNCH_NS && s.guards.offset > 0)
            .filter_map(|s| {
                let id = s.generation?;
                let repair = queued
                    .as_ref()
                    .is_some_and(|ids| guarded(s) && !ids.contains(&id));
                (repair || !covered.is_some_and(|seen| seen.includes(s))).then_some((
                    s.mtime,
                    id,
                    s.guards.offset,
                ))
            })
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

    // Only the foreground parser can certify an inode replacement. Carry
    // unfinished work to that new generation, rereading the guarded prefix
    // instead of trusting a deferred match from the replaced descriptor.
    fn rotate(&mut self, old: &Catalog, rotations: &BTreeMap<i64, i64>) -> usize {
        if rotations.is_empty() {
            return self.pending.len();
        }
        let mut deferred = Vec::new();
        self.pending.retain(|(id, _)| {
            let Some(&next) = rotations.get(id) else {
                return true;
            };
            self.retried.remove(id);
            self.waiting.remove(id);
            if let Some(p) = old.values().find(|p| p.generation == Some(*id)) {
                deferred.push((next, p.guards.offset));
            } else {
                self.partial = true;
            }
            false
        });
        let eligible = self.pending.len();
        self.pending.extend(deferred);
        eligible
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

fn bound(p: &Saved, s: &Source) -> bool {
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
}

pub(super) fn eligible(p: &Saved, s: &Source) -> bool {
    bound(p, s)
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

// Schema-7 writers can publish a full checkpoint without a native inventory
// receipt. Only the foreground can verify this case, and only when the two
// stored hashes cover every byte. Never issue a language receipt for it.
fn guarded(p: &Saved) -> bool {
    p.receipt.is_none()
        && p.generation.is_some()
        && p.mtime >= LAUNCH_NS
        && p.guards.offset == p.size
        && (1..=2 * WINDOW).contains(&p.size)
}

fn verified_foreign(db: &Connection, key: &str, g: &Group, p: &Saved, s: &Source) -> Result<bool> {
    if !guarded(p)
        || !bound(p, s)
        || !g.warm
        || g.files.len() != 1
        || s.compressed.is_some()
        || p.inode == 0
        || p.device == 0
        || p.size != s.stamp.size
        || p.mtime != s.stamp.mtime
        || !s
            .id
            .as_ref()
            .is_some_and(|id| id.logical == p.session && id.physical == p.session)
        || !p.state.as_ref().is_some_and(|st| {
            st.root_metadata.is_some()
                && !st.root_session_is_fork
                && st.history_gap_ordinal.is_none()
        })
        || !db
            .prepare_cached(
                "SELECT 1 FROM ledger_sources WHERE source_key=? AND is_missing=0 AND is_stale=0",
            )?
            .exists([key])?
    {
        return Ok(false);
    }
    match crate::checkpoint::verify(db, key, p, true) {
        Ok(()) => Ok(true),
        Err(e) if e.is::<rusqlite::Error>() => Err(e),
        Err(_) => Ok(false),
    }
}

impl Queue {
    pub(super) fn load(db: &Connection, installed: bool) -> Result<(Self, bool)> {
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
        let resumed = cursor
            .as_deref()
            .filter(|_| installed && status == Some("pending"))
            .and_then(|v| serde_json::from_str::<Queue>(v).ok())
            .filter(|q| !q.pending.is_empty());
        let consistent = installed
            && (resumed.is_some()
                || (matches!(status, Some("complete" | "partial")) && cursor.is_none()));
        let mut queue = resumed.unwrap_or_default();
        queue.partial |= status == Some("partial");
        queue.initial = initial;
        Ok((queue, consistent))
    }

    pub(super) fn needs_anchor(&self, id: i64) -> bool {
        self.waiting.contains_key(&id)
    }

    pub(super) fn resume_at(&mut self, id: i64, end: u64, p: &Saved) -> u64 {
        // 3.1.3 did not inspect incomplete turn boundaries. Recheck just
        // those sources with an outstanding legacy opener, never guess.
        if self
            .waiting
            .get(&id)
            .is_some_and(|rows| rows.iter().any(|r| !r.fragments_checked))
        {
            self.waiting.remove(&id);
            p.guards.offset
        } else {
            end
        }
    }

    pub(super) fn apply(
        &mut self,
        db: &Connection,
        id: i64,
        session: &str,
        low: u64,
        window: Window,
    ) -> Result<bool> {
        self.retried.remove(&id);
        let pending = self.waiting.remove(&id).unwrap_or_default();
        let (changed, next) = window.publish(db, id, session, low, pending, &mut self.partial)?;
        if !next.is_empty() {
            self.waiting.insert(id, next);
        }
        Ok(changed)
    }

    pub(super) fn save(&self, db: &Connection) -> Result<bool> {
        let mut changed = false;
        if self.pending.is_empty() {
            db.execute("DELETE FROM schema_meta WHERE key=?", [QUEUE])?;
        } else {
            db.execute(
                "INSERT OR REPLACE INTO schema_meta VALUES(?,?)",
                (QUEUE, serde_json::to_string(self)?),
            )?;
        }
        let coverage = serde_json::json!({"status":self.status()}).to_string();
        if self.initial.as_ref() != Some(&coverage) {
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
}

pub fn audio_pending(db: &Connection) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM schema_meta WHERE key=?1)
        AND EXISTS(SELECT 1 FROM ledger_meta WHERE key=?2 AND value=?3)",
        [QUEUE, COVERAGE, r#"{"status":"pending"}"#],
        |r| r.get(0),
    )?)
}

pub(crate) fn recover(
    db: &Connection,
    old: &Catalog,
    groups: &BTreeMap<String, Group>,
    h: &mut History<'_>,
    remaining: u64,
    rotations: &BTreeMap<i64, i64>,
) -> Result<bool> {
    let installed = usage_ledger::audio::available(db)?;
    if !installed {
        usage_ledger::audio::install(db)?;
    }
    let (mut queue, consistent) = Queue::load(db, installed)?;
    let covered = Covered::load(db)?;
    queue.partial |= old
        .values()
        .any(|p| p.generation.is_some() && p.mtime < LAUNCH_NS);
    // 3.1.3 recorded boundaries even when it couldn't inspect a foreign
    // checkpoint. Revisit those once, preserving pending work and other gaps.
    let revisit = old.values().any(guarded)
        && db.execute(
            "INSERT OR IGNORE INTO schema_meta VALUES('native-sound-guarded-v1','1')",
            [],
        )? == 1;
    queue.enqueue(old, covered.as_ref().filter(|_| consistent), revisit);
    let ready = queue.rotate(old, rotations);
    Covered::record(db)?;
    let mut changed = false;
    let mut budget = remaining.min(SLICE);
    let mut indexes = old
        .iter()
        .filter_map(|(k, p)| Some((p.generation?, (k, p))))
        .collect::<BTreeMap<_, _>>();
    for _ in 0..ready.min(8) {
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
        if end == 0
            || end > p.guards.offset
            || !(eligible(p, source)
                || (end == p.guards.offset
                    && !queue.needs_anchor(id)
                    && verified_foreign(db, key, g, p, source)?))
        {
            queue.retry(id, end);
            continue;
        }
        let guards = guard_bytes(p.guards.offset);
        if h.extra + guards > schedule::EXTRA || budget <= 2 * OVERLAP {
            queue.pending.push_front((id, end));
            break;
        }
        let end = queue.resume_at(id, end, p);
        let low = end.saturating_sub(budget - OVERLAP - 1);
        let cost = (end + OVERLAP).min(p.guards.offset) - low.saturating_sub(1);
        let before = h.bytes;
        let result = window::read(source, p, low, end, &mut h.bytes, queue.needs_anchor(id));
        budget -= cost;
        h.extra += guards.min(h.bytes - before);
        h.primary += (h.bytes - before).saturating_sub(guards);
        let Ok(window) = result else {
            // Never fail live capture for optional retrospective evidence.
            queue.retry(id, end);
            continue;
        };
        h.pins.insert(g.files[0]);
        changed |= queue.apply(db, id, &p.session, low, window)?;
        if low > 0 {
            queue.pending.push_back((id, low));
        }
    }
    changed |= queue.save(db)?;
    Ok(changed)
}
