use crate::{
    images::{artifacts, coverage, store},
    inventory::{self, meta, put},
    recovery,
    source::{Cursor, SLICE, SourceGrew, Stats},
};
use anyhow::Result;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};
use walkdir::WalkDir;

const KEY: &str = "image_backfill_state_v1";

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct State {
    version: u8,
    item_receipts: bool,
    status: String,
    artifacts_total: usize,
    tasks_total: usize,
    completed: BTreeSet<String>,
    unavailable: BTreeMap<String, String>,
    checkpoints: BTreeMap<String, Value>,
    last_served: BTreeMap<String, u64>,
    next_service_order: u64,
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

#[derive(Default)]
struct Task {
    names: Vec<String>,
    latest: Option<SystemTime>,
    owners: Vec<PathBuf>,
}

fn discover(home: &Path) -> Result<BTreeMap<String, Task>> {
    let root = home.join("generated_images");
    let mut found = BTreeMap::new();
    if !root.try_exists()? || !root.symlink_metadata()?.is_dir() {
        return Ok(found);
    }
    for dir in fs::read_dir(&root)? {
        let dir = dir?;
        let id = dir.file_name().to_string_lossy().into_owned();
        if !artifacts::TASK.is_match(&id) || !dir.file_type()?.is_dir() {
            continue;
        }
        let mut task = Task::default();
        for file in fs::read_dir(dir.path())? {
            let file = file?;
            let name = file.file_name().to_string_lossy().into_owned();
            if !artifacts::basename(&name) || !file.file_type()?.is_file() {
                continue;
            }
            task.names.push(name);
            task.latest = task
                .latest
                .max(file.metadata().and_then(|m| m.modified()).ok());
        }
        if !task.names.is_empty() {
            task.names.sort();
            found.insert(id, task);
        }
    }
    Ok(found)
}

fn owners(home: &Path, tasks: &mut BTreeMap<String, Task>) -> Result<()> {
    for root in ["sessions", "archived_sessions"] {
        let root = home.join(root);
        if !root.try_exists()? || !root.symlink_metadata()?.is_dir() {
            continue;
        }
        for file in WalkDir::new(&root).follow_links(false) {
            let file = file?;
            if !file.file_type().is_file() {
                continue;
            }
            let Some(name) = file
                .file_name()
                .to_str()
                .and_then(|s| s.strip_suffix(".jsonl"))
            else {
                continue;
            };
            for chunk in name.as_bytes().windows(36) {
                if chunk[8] != b'-' || chunk[13] != b'-' {
                    continue;
                }
                if let Ok(id) = std::str::from_utf8(chunk)
                    && let Some(task) = tasks.get_mut(id)
                    && task.owners.last().is_none_or(|p| p != file.path())
                {
                    task.owners.push(file.path().into())
                }
            }
        }
    }
    Ok(())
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
        let mut tasks = discover(home)?;
        if !state.item_receipts {
            // Pre-3.1.2 completion meant "all wrappers visited". A file
            // count can nominate a source for a single bounded recheck, but
            // never creates a receipt or proves that a tool succeeded.
            if state.version == 1 {
                retry_incomplete(db, &mut state, &tasks)?;
            }
            state.item_receipts = true;
        }
        state.version = 1;
        state.artifacts_total = tasks.values().map(|t| t.names.len()).sum();
        state.tasks_total = tasks.len();
        state.completed.retain(|id| tasks.contains_key(id));
        state.unavailable.retain(|id, _| tasks.contains_key(id));
        state.checkpoints.retain(|id, _| tasks.contains_key(id));
        state.last_served.retain(|id, n| {
            *n > 0
                && tasks.contains_key(id)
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
        if tasks.len() > state.completed.len() + state.unavailable.len() {
            owners(home, &mut tasks)?
        }
        Ok(Self {
            state,
            original,
            tasks,
            deferred: BTreeSet::new(),
        })
    }

    pub fn ready(&self) -> bool {
        self.state.completed.len() + self.state.unavailable.len() + self.deferred.len()
            < self.tasks.len()
    }
    fn pending(&self) -> bool {
        self.state.completed.len() + self.state.unavailable.len() < self.tasks.len()
    }

    fn rejected(&mut self, id: String, error: anyhow::Error) -> bool {
        // A concurrent append invalidates this slice, not the last verified
        // checkpoint. Reopen and revalidate it on the next capture only.
        if error.is::<SourceGrew>() {
            self.deferred.insert(id);
            return false;
        }
        self.state.checkpoints.remove(&id);
        self.state
            .unavailable
            .insert(id, "AppendCheckpointMismatch".into());
        true
    }

    fn select(&self) -> Option<String> {
        let pending = self.tasks.iter().filter(|(id, _)| {
            !self.state.completed.contains(*id)
                && !self.state.unavailable.contains_key(*id)
                && !self.deferred.contains(*id)
        });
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

    pub fn slice(&mut self, db: &Connection, home: &Path) -> Result<bool> {
        let mut changed = false;
        for _ in 0..128 {
            let Some(id) = self.select() else { break };
            let task = &self.tasks[&id];
            let reason = if !task
                .names
                .iter()
                .any(|name| artifacts::inspect(home, &id, name).is_some())
            {
                "invalid_artifact"
            } else if task.owners.is_empty() {
                "missing"
            } else if task.owners.len() != 1 {
                "ambiguous"
            } else {
                ""
            };
            if !reason.is_empty() {
                changed = true;
                self.state.unavailable.insert(id, reason.into());
                continue;
            }
            let mut stmt = db.prepare_cached(
                "SELECT g.generation_id FROM ledger_generations g
                JOIN ledger_sources s USING(source_id) WHERE g.status='trusted' AND s.path=?",
            )?;
            let ids = stmt
                .query_map([task.owners[0].to_string_lossy()], |r| r.get::<_, i64>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            if ids.is_empty() {
                // The language budget may not have reached this owner yet.
                // Keep it pending and let another candidate use this slot.
                self.deferred.insert(id);
                continue;
            }
            if ids.len() != 1 {
                changed = true;
                self.state.unavailable.insert(id, "ambiguous".into());
                continue;
            }
            let Some(source) = inventory::source(db, ids[0])? else {
                break;
            };
            let mut stats = Stats::default();
            let cp = self
                .state
                .checkpoints
                .get(&id)
                .cloned()
                .map(serde_json::from_value::<Cursor>)
                .transpose();
            let parsed = match cp {
                Ok(cp) => recovery::read(db, home, &source, cp.as_ref(), &mut stats, SLICE)?,
                Err(e) => Err(e.into()),
            };
            let parsed = match parsed.and_then(|parsed| {
                anyhow::ensure!(parsed.cursor.session_id == id, "image owner changed");
                source.recheck(home, &parsed, &mut stats)?;
                Ok(parsed)
            }) {
                Ok(parsed) => parsed,
                Err(e) => {
                    changed |= self.rejected(id, e);
                    break;
                }
            };
            changed = true;
            store::recover(db, &source.key, source.generation, &parsed.output.images)?;
            self.state.next_service_order = self.state.next_service_order.saturating_add(1);
            if parsed.cursor.byte_offset >= source.size
                && source.path.metadata().is_ok_and(|m| m.len() == source.size)
            {
                self.state.last_served.remove(&id);
                self.state.checkpoints.remove(&id);
                self.state.completed.insert(id);
            } else {
                if parsed.cursor.byte_offset == source.size {
                    self.deferred.insert(id.clone());
                }
                self.state
                    .last_served
                    .insert(id.clone(), self.state.next_service_order);
                self.state
                    .checkpoints
                    .insert(id, serde_json::to_value(parsed.cursor)?);
            }
            break;
        }
        Ok(changed)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn growth_defers_one_capture_without_losing_position_or_advancing_revision() {
        let mut queue = Queue {
            state: State::default(),
            original: String::new(),
            tasks: BTreeMap::from([("owner".into(), Task::default())]),
            deferred: BTreeSet::new(),
        };
        let cursor = json!({"byte_offset":12345});
        queue
            .state
            .checkpoints
            .insert("owner".into(), cursor.clone());
        assert!(!queue.rejected("owner".into(), SourceGrew.into()));
        assert!(!queue.ready() && queue.pending());
        assert_eq!(queue.state.checkpoints["owner"], cursor);
        queue.deferred.clear();
        assert_eq!(queue.select().as_deref(), Some("owner"));
        assert!(queue.rejected("owner".into(), anyhow::anyhow!("bad guards")));
        assert!(!queue.pending() && queue.state.checkpoints.is_empty());
        assert_eq!(queue.state.unavailable["owner"], "AppendCheckpointMismatch");
    }
}
