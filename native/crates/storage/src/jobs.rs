//! One owned queue; at most one selected tree has active readers. Completed
//! handles expire first. There is no process-global job or path registry.
use crate::analysis::{self, Control, Report};
use crate::{SelectableSnapshot, Selection, selection::SelectionChanged};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
};
use uuid::Uuid;

const LIMIT: usize = 32;

#[derive(Default)]
pub struct Jobs {
    registry: Mutex<Registry>,
    identity: Arc<()>,
}

#[derive(Debug)]
pub struct QueueFull;

impl std::fmt::Display for QueueFull {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Storage queue is full")
    }
}
impl std::error::Error for QueueFull {}

/// Only the caller that started a selected operation gets its capability.
/// Retaining it pins the frozen result independently of normal job eviction.
/// Dropping it cancels unpublished work without stopping the shared queue.
pub struct SelectedJob {
    registry: Weak<()>,
    job: Arc<Job>,
}

impl Drop for SelectedJob {
    fn drop(&mut self) {
        self.job.request_cancel();
    }
}

impl SelectedJob {
    pub fn live(&self) -> bool {
        self.registry.strong_count() > 0
    }

    pub fn finished(&self) -> bool {
        self.job.finished()
    }

    fn require_registry(&self, jobs: &Jobs) -> Result<()> {
        ensure!(
            self.registry.ptr_eq(&Arc::downgrade(&jobs.identity)),
            "operation not found"
        );
        Ok(())
    }

    pub fn status(&self, jobs: &Jobs) -> Result<Value> {
        self.require_registry(jobs)?;
        Ok(self.job.status())
    }

    pub fn cancel(&self, jobs: &Jobs) -> Result<Value> {
        self.require_registry(jobs)?;
        Ok(self.job.cancel())
    }
}

#[derive(Default)]
struct Registry {
    recent: VecDeque<Arc<Job>>,
    worker: Option<(mpsc::SyncSender<Task>, thread::JoinHandle<()>)>,
    stopped: Arc<AtomicBool>,
}

enum Task {
    Analyze(Work),
    Inventory {
        home: PathBuf,
        keys: Vec<String>,
        reply: mpsc::Sender<Result<SelectableSnapshot>>,
    },
}

struct Work {
    home: PathBuf,
    tree_id: String,
    selection: Option<Selection>,
    job: Arc<Job>,
}

struct Job {
    id: String,
    selected: bool,
    state: Mutex<Value>,
    control: Control,
}

impl Job {
    fn new(selected: bool) -> Self {
        let id = Uuid::new_v4().to_string();
        let kind = if selected {
            "companion-storage-analysis"
        } else {
            "storage-analysis"
        };
        let state = Mutex::new(json!({
            "operation_id":id,"kind":kind,"state":"queued","created_at":crate::now(),
            "completed_at":"","progress":{},"result":{},"error":""
        }));
        Self {
            id,
            selected,
            state,
            control: Control::default(),
        }
    }

    fn status(&self) -> Value {
        self.state.lock().unwrap().clone()
    }

    fn finished(&self) -> bool {
        self.state.lock().unwrap()["completed_at"] != ""
    }

    fn request_cancel(&self) {
        let mut state = self.state.lock().unwrap();
        if state["completed_at"] == "" {
            self.control.request_cancel();
            if state["state"] == "queued" {
                state["state"] = "cancelled".into();
                state["completed_at"] = crate::now().into();
            }
        }
    }

    fn cancel(&self) -> Value {
        self.request_cancel();
        self.status()
    }

    fn run(&self, work: &Work) {
        {
            let mut state = self.state.lock().unwrap();
            if state["state"] != "queued" {
                return;
            }
            state["state"] = "running".into();
        }
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            analysis::run(
                &work.home,
                &work.tree_id,
                &self.control,
                &mut |p| self.state.lock().unwrap()["progress"] = p,
                work.selection
                    .as_ref()
                    .map_or(Report::Counts, Report::Selected),
            )
        }));
        let mut state = self.state.lock().unwrap();
        state["completed_at"] = crate::now().into();
        if self.control.cancel.load(Ordering::Acquire) {
            state["state"] = "cancelled".into();
        } else if let Ok(Ok(result)) = outcome {
            state["state"] = "completed".into();
            state["result"] = result;
        } else {
            state["state"] = "failed".into();
            // Never reflect arbitrary input, file contents, or SQLite errors.
            state["error"] = match outcome {
                Ok(Err(e)) if e.is::<SelectionChanged>() => {
                    "StorageSelectionChanged: Selected tree membership changed"
                }
                Ok(Err(e)) if e.to_string() == "Task tree not found" => {
                    "StorageAnalysisError: Task tree not found"
                }
                _ => "StorageAnalysisError: Could not analyze task storage",
            }
            .into();
        }
    }
}

impl Registry {
    fn lookup(&self, id: &str) -> Result<&Job> {
        self.recent
            .iter()
            .find(|j| !j.selected && j.id == id)
            .map(Arc::as_ref)
            .context("operation not found")
    }

    fn enqueue(&mut self, work: Task) -> Result<()> {
        ensure!(
            !self.stopped.load(Ordering::Acquire),
            "Storage jobs stopped"
        );
        if self.worker.is_none() {
            let (tx, rx) = mpsc::sync_channel::<Task>(LIMIT);
            let stopped = self.stopped.clone();
            let worker = thread::Builder::new()
                .name("storage-analysis".into())
                .spawn(move || {
                    for task in rx {
                        match task {
                            Task::Analyze(work) => work.job.run(&work),
                            Task::Inventory { home, keys, reply } => {
                                // A failed inventory must not strand jobs behind it.
                                let result = std::panic::catch_unwind(|| {
                                    crate::selection::load(&home, &keys, &stopped)
                                })
                                .unwrap_or_else(|_| {
                                    Err(anyhow::anyhow!("Storage inventory failed"))
                                });
                                let _ = reply.send(result);
                            }
                        }
                    }
                })?;
            self.worker = Some((tx, worker));
        }
        self.worker
            .as_ref()
            .unwrap()
            .0
            .try_send(work)
            .map_err(|err| match err {
                mpsc::TrySendError::Full(_) => QueueFull.into(),
                mpsc::TrySendError::Disconnected(_) => anyhow::anyhow!("Storage queue unavailable"),
            })
    }
}

impl Jobs {
    /// Serialize metadata refresh with content publication. Never hold the
    /// registry while waiting: other requests can poll or cancel either job.
    pub fn selectable_snapshot(&self, home: &Path, keys: &[String]) -> Result<SelectableSnapshot> {
        let (reply, result) = mpsc::channel();
        self.registry.lock().unwrap().enqueue(Task::Inventory {
            home: home.into(),
            keys: keys.into(),
            reply,
        })?;
        result.recv()?
    }

    pub fn start(&self, home: &Path, tree_id: &str) -> Result<Value> {
        Ok(self.submit(home, tree_id.trim(), None)?.1)
    }

    pub fn start_selected(
        &self,
        home: &Path,
        selection: Selection,
    ) -> Result<(SelectedJob, Value)> {
        let root = selection.root.clone();
        let (job, queued) = self.submit(home, &root, Some(selection))?;
        Ok((
            SelectedJob {
                registry: Arc::downgrade(&self.identity),
                job,
            },
            queued,
        ))
    }

    fn submit(
        &self,
        home: &Path,
        tree_id: &str,
        selection: Option<Selection>,
    ) -> Result<(Arc<Job>, Value)> {
        ensure!(
            !tree_id.is_empty() && tree_id.len() <= 1_048_600,
            "Invalid tree_id"
        );
        let mut registry = self.registry.lock().unwrap();
        let evict = if registry.recent.len() >= LIMIT {
            Some(
                registry
                    .recent
                    .iter()
                    .position(|j| j.finished())
                    .ok_or(QueueFull)?,
            )
        } else {
            None
        };
        let job = Arc::new(Job::new(selection.is_some()));
        let queued = job.status();
        registry.enqueue(Task::Analyze(Work {
            home: home.to_owned(),
            tree_id: tree_id.to_owned(),
            selection,
            job: job.clone(),
        }))?;
        if let Some(index) = evict {
            registry.recent.remove(index);
        }
        registry.recent.push_back(job.clone());
        Ok((job, queued))
    }

    pub fn status(&self, id: &str) -> Result<Value> {
        Ok(self.registry.lock().unwrap().lookup(id)?.status())
    }

    pub fn cancel(&self, id: &str) -> Result<Value> {
        Ok(self.registry.lock().unwrap().lookup(id)?.cancel())
    }

    pub fn stop(&self) {
        let mut registry = self.registry.lock().unwrap();
        registry.stopped.store(true, Ordering::Release);
        for job in &registry.recent {
            job.request_cancel();
        }
        if let Some((tx, worker)) = registry.worker.take() {
            drop(tx);
            let _ = worker.join();
        }
    }
}

impl Drop for Jobs {
    fn drop(&mut self) {
        self.stop()
    }
}
