//! Coalesce writer closes, including non-capture publications. Never perform
//! WAL reclaim in the scheduler, request handler or capture worker.
use anyhow::Result;
use chrono::Utc;
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use usage_ledger::{CheckpointResult, CollectorLock};

pub(crate) struct Maintenance {
    owner: Arc<CollectorLock>,
    runtime: Value,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    worker: Option<JoinHandle<Result<CheckpointResult>>>,
    generation: Option<u64>,
    complete: bool,
    reclaim: bool,
    retry: Option<Instant>,
    failures: u32,
    last: Option<Value>,
}

impl State {
    fn pending(&self, generation: u64) -> bool {
        !self.complete || self.generation != Some(generation)
    }

    fn ready(&self, generation: u64, now: Instant) -> bool {
        self.worker.is_none()
            && self.pending(generation)
            && (self.generation != Some(generation) || self.retry.is_none_or(|at| now >= at))
    }

    fn record(&mut self, outcome: Option<CheckpointResult>, generation: u64, now: Instant) {
        self.complete = outcome.as_ref().is_some_and(CheckpointResult::finished);
        let mut result = match outcome {
            Some(result) => json!(result),
            None => json!({"outcome":"error","error_type":"checkpoint_failed"}),
        };
        result["completed_at"] = Utc::now().to_rfc3339().into();
        self.last = Some(result);
        if self.complete {
            if self.generation == Some(generation) {
                self.reclaim = false;
            }
            self.failures = 0;
            self.retry = None;
        } else {
            let delay = (1u64 << self.failures).min(60);
            self.failures = (self.failures + 1).min(6);
            self.retry = Some(now + Duration::from_secs(delay));
        }
    }

    fn reap(&mut self, owner: &CollectorLock) {
        if self.worker.as_ref().is_some_and(JoinHandle::is_finished) {
            let result = self.worker.take().unwrap().join().ok().and_then(Result::ok);
            self.record(result, owner.generation(), Instant::now());
        }
    }
}

impl Maintenance {
    pub fn new(owner: Arc<CollectorLock>) -> Self {
        let runtime = usage_ledger::identity()
            .map(|id| json!({"version":id["version"],"source_id":id["source_id"]}))
            .unwrap_or(Value::Null);
        Self {
            owner,
            runtime,
            // Startup also recovers reclaim eligibility lost on shutdown.
            state: Mutex::new(State {
                reclaim: true,
                ..State::default()
            }),
        }
    }

    pub fn rebuilt(&self) {
        let mut s = self.state.lock().unwrap();
        s.reclaim = true;
        // Invalidate even an already-running PASSIVE on the same generation.
        s.generation = None;
    }

    pub fn tick(&self) {
        let mut s = self.state.lock().unwrap();
        s.reap(&self.owner);
        let generation = self.owner.generation();
        let now = Instant::now();
        if self.runtime.is_null() || !s.ready(generation, now) {
            return;
        }
        if s.generation != Some(generation) {
            s.failures = 0;
        }
        s.generation = Some(generation);
        s.complete = false;
        let owner = self.owner.clone();
        let reclaim = s.reclaim;
        match thread::Builder::new()
            .name("usage-wal".into())
            .spawn(move || owner.checkpoint(reclaim))
        {
            Ok(worker) => s.worker = Some(worker),
            Err(_) => s.record(None, generation, now),
        }
    }

    pub fn status(&self) -> Value {
        let mut s = self.state.lock().unwrap();
        s.reap(&self.owner);
        let pending = s.pending(self.owner.generation());
        json!({
            "pending":pending, "running":s.worker.is_some(), "reclaim_pending":s.reclaim,
            "runtime":self.runtime, "runtime_error":self.runtime.is_null().then_some("runtime unavailable"),
            "last_result":s.last,
        })
    }

    // Only called after the event loop stops dispatching ticks. The worker
    // retains collector ownership until its SQLite connection has closed.
    pub fn drain(&self) {
        let worker = self.state.lock().unwrap().worker.take();
        if let Some(worker) = worker {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_back_off_but_a_new_generation_does_not_wait() {
        let mut s = State {
            generation: Some(5),
            ..Default::default()
        };
        let now = Instant::now();
        for seconds in [1, 2, 4, 8, 16, 32, 60, 60] {
            s.record(None, 5, now);
            assert!(!s.ready(5, now));
            assert!(s.ready(6, now));
            assert_eq!(s.retry, Some(now + Duration::from_secs(seconds)));
        }
        s.record(
            Some(CheckpointResult {
                outcome: "reclaimed",
                ..Default::default()
            }),
            5,
            now,
        );
        assert!(!s.pending(5));
        assert!(s.pending(6));
        assert_eq!(s.failures, 0);
    }

    #[test]
    fn idle_worker_status_is_bound_to_its_original_generation() -> Result<()> {
        let root = tempfile::tempdir()?;
        let dir = root.path().join(".codex-usage");
        std::fs::create_dir(&dir)?;
        let owner = Arc::new(CollectorLock::try_acquire(&dir)?.unwrap());
        let path = dir.join("usage-ledger.sqlite3");
        drop(owner.startup()?);
        let m = Maintenance::new(owner.clone());
        let initial = m.status();
        assert_eq!(initial["pending"], true);
        assert_eq!(initial["runtime"]["version"], "3.54.1");
        assert!(initial["last_result"].is_null());
        m.tick();
        // Deliberately finish a new writer before collecting the first result.
        // Do not depend on thread scheduling or a clock tick.
        {
            let s = m.state.lock().unwrap();
            let worker = s.worker.as_ref().unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            while !worker.is_finished() {
                assert!(Instant::now() < deadline);
                thread::sleep(Duration::from_millis(5));
            }
        }
        drop(usage_ledger::open_writer(&path)?);
        let after = m.status();
        assert_eq!(after["last_result"]["outcome"], "absent");
        assert_eq!(after["reclaim_pending"], true);
        assert_eq!(after["running"], false);
        m.tick();
        let deadline = Instant::now() + Duration::from_secs(5);
        while m.status()["running"] == true {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }
        drop(usage_ledger::open_reader(&path)?);
        assert_eq!(m.status()["pending"], false);
        m.tick();
        assert!(m.state.lock().unwrap().worker.is_none());
        drop(usage_ledger::open_writer(&path)?);
        assert_eq!(m.status()["pending"], true);
        assert_eq!(m.status()["reclaim_pending"], false);
        m.tick();
        m.rebuilt();
        // A previous ordinary attempt cannot clear a later rebuild event.
        let deadline = Instant::now() + Duration::from_secs(5);
        while m.status()["running"] == true {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(m.status()["pending"], true);
        assert_eq!(m.status()["reclaim_pending"], true);
        m.tick();
        m.drain();
        Ok(())
    }
}
