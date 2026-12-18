//! A collector lease is bound to one canonical managed ledger. The file
//! handle never escapes: callers cannot manufacture ownership from a path.
use super::{RefreshLock, maintenance, privacy};
use anyhow::{Context, Result, ensure};
use rusqlite::Connection;
use std::{
    fs::File,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

pub struct CollectorLock {
    pub(crate) path: PathBuf,
    pub(crate) activity: super::admission::Activity,
    pub(crate) identity: OnceLock<String>,
    managed: OnceLock<Arc<super::rollout::Binding>>,
    lock: File,
}

impl CollectorLock {
    pub fn try_acquire(dir: &Path) -> Result<Option<Self>> {
        ensure!(dir.is_dir(), "missing collector state directory");
        let path = privacy::canonical(&dir.join("usage-ledger.sqlite3"), true)?;
        ensure!(
            path.parent()
                .and_then(Path::file_name)
                .is_some_and(|n| n.eq_ignore_ascii_case(".codex-usage"))
                && path
                    .file_name()
                    .is_some_and(|n| n.eq_ignore_ascii_case("usage-ledger.sqlite3")),
            "expected managed collector ledger"
        );
        let Some(lock) = maintenance::try_lock(&path.with_file_name("agent.lock"))? else {
            return Ok(None);
        };
        let activity = super::admission::Activity::new(&path);
        Ok(Some(Self {
            path,
            lock,
            activity,
            identity: Default::default(),
            managed: Default::default(),
        }))
    }

    pub fn verify(&self) -> Result<()> {
        privacy::secure_lock(&self.path.with_file_name("agent.lock"), &self.lock)
    }

    pub fn generation(&self) -> u64 {
        self.activity.generation()
    }

    /// Standalone and compatibility profiles keep the released contract.
    pub fn startup(&self) -> Result<(Connection, RefreshLock)> {
        self.start(false)
    }

    /// Production-only, verified one-way adoption or restart.
    pub fn startup_managed(&self) -> Result<(Connection, RefreshLock)> {
        self.start(true)
    }

    /// Retain the parser guard through
    /// interrupted-run recovery, before publishing a descriptor or starting work.
    fn start(&self, managed: bool) -> Result<(Connection, RefreshLock)> {
        ensure!(self.identity.get().is_none(), "collector already started");
        self.verify()?;
        let path = &self.path;
        let refresh = maintenance::try_lock_refresh(path)?;
        let _lease = self
            .activity
            .try_idle()
            .context("ledger in use during collector startup")?;
        let verify = || {
            self.verify()?;
            refresh.verify(path)
        };
        let (db, binding) = if managed {
            let (db, binding) = super::rollout::startup(path, &verify)?;
            (db, Some(binding))
        } else {
            (super::writer(path, Some(&verify))?, None)
        };
        verify()?;
        self.identity
            .set(super::file_identity(&db)?)
            .map_err(|_| anyhow::anyhow!("collector already started"))?;
        if let Some(binding) = binding {
            self.managed
                .set(binding.clone())
                .map_err(|_| anyhow::anyhow!("collector already started"))?;
            self.activity.bind(&binding);
        }
        Ok((db, refresh))
    }
}
