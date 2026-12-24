//! Artifact-first scheduling, shared with the historical timing budget.
mod archive;
mod owners;
mod plain;

use crate::{
    images::{Changes, artifacts, coverage, store},
    inventory::{self, meta, put},
    source::{Source, SourceGrew},
};
use anyhow::{Context, Result};
use owners::{Candidate, Page, Task};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

const KEY: &str = "image_backfill_state_v1";
const MISMATCH: &str = "AppendCheckpointMismatch";

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct State {
    version: u8,
    item_receipts: bool,
    archive_receipts: bool,
    status: String,
    artifacts_total: usize,
    tasks_total: usize,
    completed: BTreeSet<String>,
    unavailable: BTreeMap<String, String>,
    checkpoints: BTreeMap<String, Value>,
    last_served: BTreeMap<String, u64>,
    next_service_order: u64,
    // Only needed while a task has outstanding or unavailable pages.
    // Empty reason means this page was successfully checked.
    visited: BTreeMap<String, BTreeMap<String, String>>,
}

pub fn image_status(db: &Connection) -> Result<Value> {
    let value = meta(db, KEY)?;
    let state = value
        .as_deref()
        .and_then(|s| serde_json::from_str::<State>(s).ok())
        .unwrap_or_default();
    let status = if value.is_none() {
        "pending"
    } else if state.status.is_empty() {
        "partial"
    } else {
        &state.status
    };
    Ok(
        json!({"status":status,"complete":status=="complete","artifacts_total":state.artifacts_total,
        "tasks_total":state.tasks_total,"tasks_completed":state.completed.len(),"tasks_unavailable":state.unavailable.len(),
        "pending_tasks":state.tasks_total.saturating_sub(state.completed.len()+state.unavailable.len())}),
    )
}

fn retry_incomplete(
    db: &Connection,
    state: &mut State,
    tasks: &BTreeMap<String, Task>,
) -> Result<()> {
    let mut stmt = db.prepare(&format!(
        "SELECT task_id,total(output_count) FROM ({}) WHERE outcome='succeeded' GROUP BY task_id",
        usage_ledger::TRUSTED_IMAGES
    ))?;
    let recorded = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, f64>(1)?))
        })?
        .collect::<rusqlite::Result<BTreeMap<_, _>>>()?;
    for (id, task) in tasks {
        if task.names.len() as f64 > recorded.get(id).copied().unwrap_or_default() {
            state.completed.remove(id);
            state.unavailable.remove(id);
            state.checkpoints.remove(id);
            state.last_served.remove(id);
        }
    }
    Ok(())
}

enum Step {
    Complete(Changes),
    Slice(Changes, Value),
    Wait,
}

pub struct Queue {
    state: State,
    original: String,
    tasks: BTreeMap<String, Task>,
    deferred: BTreeSet<String>,
}

impl Queue {
    pub fn load(db: &Connection, home: &Path) -> Result<Self> {
        let value = meta(db, KEY)?;
        let mut state = value
            .as_deref()
            .and_then(|s| serde_json::from_str::<State>(s).ok())
            .filter(|s| s.version == 1)
            .unwrap_or_default();
        let original = serde_json::to_string(&state)?;
        let mut tasks = owners::discover(home)?;
        if state.version == 1 && (!state.item_receipts || !state.archive_receipts) {
            // One upgrade pass, not a standing requirement for PNG counts
            // to equal output counts. Old cursors have no owner binding.
            retry_incomplete(db, &mut state, &tasks)?;
            state.checkpoints.clear();
            state.visited.clear();
        }
        state.version = 1;
        state.item_receipts = true;
        state.archive_receipts = true;
        state.artifacts_total = tasks.values().map(|t| t.names.len()).sum();
        state.tasks_total = tasks.len();
        state.completed.retain(|id| tasks.contains_key(id));
        state
            .visited
            .retain(|id, _| tasks.contains_key(id) && !state.completed.contains(id));
        state
            .checkpoints
            .retain(|id, _| tasks.contains_key(id) && !state.completed.contains(id));
        state.unavailable.clear();
        owners::attach(db, home, &mut tasks, &state.completed)?;
        for (id, visited) in &mut state.visited {
            let pages = &tasks[id].pages;
            visited.retain(|stamp, reason| pages.iter().any(|p| p.key(reason) == stamp));
        }
        let mut queue = Self {
            state,
            original,
            tasks,
            deferred: BTreeSet::new(),
        };
        for id in queue.state.visited.keys().cloned().collect::<Vec<_>>() {
            queue.settle(&id);
        }
        let state = &mut queue.state;
        state.last_served.retain(|id, n| {
            *n > 0
                && queue.tasks.contains_key(id)
                && !state.completed.contains(id)
                && !state.unavailable.contains_key(id)
        });
        state.next_service_order = state.next_service_order.max(
            state
                .last_served
                .values()
                .max()
                .copied()
                .unwrap_or_default(),
        );
        Ok(queue)
    }

    pub fn ready(&self) -> bool {
        self.state.completed.len() + self.state.unavailable.len() + self.deferred.len()
            < self.tasks.len()
    }

    pub fn progress(&self) -> u64 {
        self.state.next_service_order
    }

    fn pending(&self) -> bool {
        self.state.completed.len() + self.state.unavailable.len() < self.tasks.len()
    }

    fn settle(&mut self, id: &str) {
        let visited = &self.state.visited[id];
        if visited.len() != self.tasks[id].pages.len() {
            return;
        }
        self.state.last_served.remove(id);
        self.state.checkpoints.remove(id);
        if let Some(reason) = visited.values().find(|s| !s.is_empty()) {
            self.state.unavailable.insert(id.into(), reason.clone());
        } else {
            self.state.completed.insert(id.into());
            self.state.visited.remove(id);
        }
    }

    fn finish(&mut self, id: &str, stamp: String, reason: &str) {
        self.state.checkpoints.remove(id);
        self.state
            .visited
            .entry(id.into())
            .or_default()
            .insert(stamp, reason.into());
        self.settle(id);
    }

    fn rejected(&mut self, id: String, stamp: String, error: anyhow::Error) {
        // A concurrent append invalidates this slice, not the last verified
        // checkpoint. Revalidate it on the next capture only.
        if error.is::<SourceGrew>() {
            self.deferred.insert(id);
        } else {
            self.finish(&id, stamp, MISMATCH);
        }
    }

    fn served(&mut self, id: &str) {
        self.state.next_service_order = self.state.next_service_order.saturating_add(1);
        self.state
            .last_served
            .insert(id.into(), self.state.next_service_order);
    }

    fn select(&self) -> Option<String> {
        let pending = self.tasks.iter().filter(|(id, _)| {
            !self.state.completed.contains(*id)
                && !self.state.unavailable.contains_key(*id)
                && !self.deferred.contains(*id)
        });
        // Only one decoder is retained. Complete its frame before admitting
        // another archive. Timing still owns its reserved capture slot.
        if let Some((id, _)) = pending.clone().find(|(id, _)| {
            self.state
                .checkpoints
                .get(*id)
                .is_some_and(|v| v["archive"].is_string())
        }) {
            return Some(id.clone());
        }
        if let Some((id, _)) = pending
            .clone()
            .filter(|(id, _)| !self.state.last_served.contains_key(*id))
            .max_by_key(|(id, t)| (t.latest, *id))
        {
            return Some(id.clone());
        }
        pending
            .min_by_key(|(id, t)| (self.state.last_served.get(*id), Reverse(t.latest), *id))
            .map(|(id, _)| id.clone())
    }

    fn next(&self, id: &str) -> Option<&Page> {
        let visited = self.state.visited.get(id);
        let active = self
            .state
            .checkpoints
            .get(id)
            .and_then(|v| v["archive"].as_str());
        self.tasks[id]
            .pages
            .iter()
            .filter(|p| {
                visited.is_none_or(|v| {
                    !v.contains_key(&p.identity)
                        && !v.contains_key(&p.fingerprint)
                        && !v.contains_key(&p.artifact_stamp)
                })
            })
            .min_by_key(|p| {
                (
                    active != Some(&p.fingerprint),
                    matches!(p.candidate, Candidate::Waiting),
                )
            })
    }

    pub fn slice(&mut self, db: &Connection, home: &Path) -> Result<bool> {
        for _ in 0..128 {
            let Some(id) = self.select() else { break };
            let page = self.next(&id).context("missing image backfill page")?;
            let stamp = page.fingerprint.clone();
            if !self.tasks[&id]
                .names
                .iter()
                .any(|name| artifacts::inspect(home, &id, name).is_some())
            {
                self.finish(&id, page.artifact_stamp.clone(), "invalid_artifact");
                continue;
            }
            let (generation, path) = match &page.candidate {
                Candidate::Blocked(reason) => {
                    self.finish(&id, stamp, reason);
                    continue;
                }
                Candidate::Waiting => {
                    // A new plaintext owner may still be queued by ingest.
                    self.state.checkpoints.remove(&id);
                    self.served(&id);
                    self.deferred.insert(id);
                    continue;
                }
                Candidate::Ready { generation, path } => (*generation, path),
            };
            let source = inventory::source(db, generation)?.context("image authority lost")?;
            let checkpoint = self.state.checkpoints.get(&id);
            let compressed = path.extension().is_some_and(|ext| ext == "zst");
            let step = if compressed {
                archive::read(db, home, &source, path, &id, &stamp, checkpoint)
            } else {
                plain::read(db, home, &source, path, &id, &page.identity, checkpoint)
            };
            // Bad files are terminal for this fingerprint only. Never turn
            // a database failure into a successful partial publication.
            match step {
                Err(e) if e.is::<rusqlite::Error>() => return Err(e),
                Err(e) => self.rejected(id, stamp, e),
                Ok(Step::Wait) => {
                    self.deferred.insert(id);
                }
                Ok(Step::Slice(changes, cursor)) => {
                    self.served(&id);
                    self.state.checkpoints.insert(id, cursor);
                    return publish(db, &source, changes);
                }
                Ok(Step::Complete(changes)) => {
                    let identity = page.identity.clone();
                    self.served(&id);
                    self.finish(&id, identity, "");
                    let changed = publish(db, &source, changes)?;
                    if compressed {
                        coverage::mark(db, &source)?;
                    }
                    return Ok(changed);
                }
            }
            break;
        }
        Ok(false)
    }

    pub fn save(mut self, db: &Connection) -> Result<()> {
        let signals = coverage::unresolved(db)?;
        self.state.status = if !self.state.unavailable.is_empty() || signals == "partial" {
            "partial"
        } else if self.pending() || signals == "pending" {
            "pending"
        } else {
            "complete"
        }
        .into();
        let value = serde_json::to_string(&self.state)?;
        if self.original != value {
            put(db, KEY, &value)?;
        }
        Ok(())
    }
}

fn publish(db: &Connection, source: &Source, changes: Changes) -> Result<bool> {
    store::recover(db, &source.key, source.generation, &changes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn growth_defers_one_capture_without_losing_position_or_advancing_revision() {
        let mut queue = Queue {
            state: State::default(),
            original: String::new(),
            tasks: BTreeMap::from([(
                "owner".into(),
                Task {
                    pages: vec![Page {
                        candidate: Candidate::Waiting,
                        fingerprint: "proof".into(),
                        identity: "identity".into(),
                        artifact_stamp: "artifact".into(),
                    }],
                    ..Task::default()
                },
            )]),
            deferred: BTreeSet::new(),
        };
        let cursor = json!({"byte_offset":12345});
        queue
            .state
            .checkpoints
            .insert("owner".into(), cursor.clone());
        queue.rejected("owner".into(), "proof".into(), SourceGrew.into());
        assert!(!queue.ready() && queue.pending());
        assert_eq!(queue.state.checkpoints["owner"], cursor);
        queue.deferred.clear();
        assert_eq!(queue.select().as_deref(), Some("owner"));
        queue.rejected(
            "owner".into(),
            "proof".into(),
            anyhow::anyhow!("bad guards"),
        );
        assert!(!queue.pending() && queue.state.checkpoints.is_empty());
        assert_eq!(queue.state.unavailable["owner"], "AppendCheckpointMismatch");
    }
}
