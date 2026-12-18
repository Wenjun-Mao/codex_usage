//! Per-path lifetime admission. No SQLite lock or global registry mutex is
//! held while waiting for another thread's writer to close (ADR 0072).
use anyhow::{Result, ensure};
use rusqlite::{Connection, functions::FunctionFlags};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, LazyLock, Mutex, Weak};
use std::thread::{self, ThreadId};

#[derive(Default)]
struct State {
    owner: Option<ThreadId>,
    writers: usize,
    waiting: usize,
    readers: usize,
    generation: u64,
    managed: Weak<super::rollout::Binding>,
}

#[derive(Default)]
struct Gate {
    state: Mutex<State>,
    released: Condvar,
    parser_start: Mutex<()>,
}

static GATES: LazyLock<Mutex<HashMap<PathBuf, Arc<Gate>>>> = LazyLock::new(Default::default);

// Pin the path's counters while a collector is alive, even between opens.
pub(crate) struct Activity {
    path: PathBuf,
    gate: Arc<Gate>,
}

impl Activity {
    pub fn parser_start(&self) -> &Mutex<()> {
        &self.gate.parser_start
    }

    pub fn new(path: &Path) -> Self {
        let gate = GATES
            .lock()
            .unwrap()
            .entry(path.to_owned())
            .or_default()
            .clone();
        Self {
            path: path.to_owned(),
            gate,
        }
    }

    pub fn generation(&self) -> u64 {
        self.gate.state.lock().unwrap().generation
    }

    pub fn bind(&self, binding: &Arc<super::rollout::Binding>) {
        self.gate.state.lock().unwrap().managed = Arc::downgrade(binding);
    }

    pub fn try_idle(&self) -> Option<Lease> {
        let mut s = self.gate.state.lock().unwrap();
        if s.readers != 0 || s.writers != 0 || s.waiting != 0 {
            return None;
        }
        s.owner = Some(thread::current().id());
        s.writers = 1;
        Some(Lease {
            activity: Activity {
                path: self.path.clone(),
                gate: self.gate.clone(),
            },
            writer: true,
            notify: false,
        })
    }
}

impl Drop for Activity {
    fn drop(&mut self) {
        let mut registry = GATES.lock().unwrap();
        if Arc::strong_count(&self.gate) == 2 {
            registry.remove(&self.path);
        }
    }
}

pub(crate) struct Lease {
    activity: Activity,
    writer: bool,
    notify: bool,
}

impl Lease {
    pub fn binding(&self) -> Option<Arc<super::rollout::Binding>> {
        self.activity.gate.state.lock().unwrap().managed.upgrade()
    }

    pub(crate) fn acquire(path: &Path, writer: bool) -> Self {
        let activity = Activity::new(path);
        let gate = &activity.gate;
        let mut state = gate.state.lock().unwrap();
        if writer {
            let me = thread::current().id();
            state.waiting += 1;
            while state.owner.is_some_and(|id| id != me) {
                state = gate.released.wait(state).unwrap();
            }
            state.waiting -= 1;
            state.owner = Some(me);
            state.writers += 1;
        } else {
            state.readers += 1;
        }
        drop(state);
        Self {
            activity,
            writer,
            notify: writer,
        }
    }

    pub(crate) fn attach(self, db: &Connection) -> Result<()> {
        // SQLite destroys this private function's closure on connection close.
        // Keep admission separate from the public epoch function: replacing the
        // latter must not also release a still-live writer.
        db.create_scalar_function(
            "codex_usage_idle_writer",
            0,
            FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DIRECTONLY,
            move |_| Ok(self.idle()),
        )?;
        Ok(())
    }

    pub(crate) fn idle(&self) -> bool {
        let state = self.activity.gate.state.lock().unwrap();
        self.writer && state.writers == 1 && state.waiting == 0 && state.readers == 0
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let gate = &self.activity.gate;
        let mut state = gate.state.lock().unwrap();
        if self.writer {
            if self.notify {
                state.generation = state.generation.wrapping_add(1);
            }
            state.writers -= 1;
            if state.writers == 0 {
                state.owner = None;
                gate.released.notify_one();
            }
        } else {
            state.readers -= 1;
        }
    }
}

pub(crate) fn idle(db: &Connection) -> Result<bool> {
    ensure!(db.is_autocommit(), "checkpoint requires an idle writer");
    Ok(db.query_row("select codex_usage_idle_writer()", [], |r| r.get(0))?)
}
