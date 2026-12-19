//! At most one speculative read. No ledger connection crosses this boundary.
use super::{Pending, Ready};
use anyhow::{Result, ensure};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::Instant,
};

pub(super) struct Worker {
    home: PathBuf,
    root: PathBuf,
    ledger: String,
    stop: Arc<AtomicBool>,
    task: Option<JoinHandle<Result<Ready>>>,
}

impl Worker {
    pub fn start(mut job: Box<Pending>) -> Result<Self> {
        let stop = Arc::<AtomicBool>::default();
        let cancel = stop.clone();
        let home = job.chain.index.home.clone();
        let root = job.chain.index.root.clone();
        let ledger = job.ledger.clone();
        let task = thread::Builder::new()
            .name("usage-archive".into())
            .spawn(move || {
                loop {
                    ensure!(!cancel.load(Ordering::Relaxed), "archive scan stopped");
                    if let Some(parsed) = job.advance(Instant::now())? {
                        return Ok(Ready { job, parsed });
                    }
                    thread::yield_now();
                }
            })?;
        Ok(Self {
            home,
            root,
            ledger,
            stop,
            task: Some(task),
        })
    }

    pub fn matches(&self, home: &Path, root: &Path, ledger: &str) -> bool {
        self.home == home && self.root == root && self.ledger == ledger
    }

    pub fn finished(&self) -> bool {
        self.task.as_ref().unwrap().is_finished()
    }

    pub fn finish(mut self) -> Result<Ready> {
        self.task
            .take()
            .unwrap()
            .join()
            .map_err(|_| anyhow::anyhow!("archive decoding interrupted"))?
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if let Some(handle) = self.task.take() {
            self.stop.store(true, Ordering::Relaxed);
            let _ = handle.join();
        }
    }
}
