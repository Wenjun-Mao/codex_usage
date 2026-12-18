use anyhow::{Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};
use usage_ledger::CollectorLock;

use crate::{Backend, cli::Args, private, settings::Settings};

const DB_NAMES: [&str; 2] = ["usage-ledger.sqlite3", "storage-diagnostics.sqlite3"];

pub(crate) struct Owner {
    dir: PathBuf,
    token: Option<String>,
    pub lock: Arc<CollectorLock>,
}

impl Owner {
    pub fn acquire(home: &Path) -> Result<Option<Self>> {
        let dir = home.join(".codex-usage");
        private::directory(&dir, true)?;
        let Some(lock) = CollectorLock::try_acquire(&dir)? else {
            return Ok(None);
        };
        Ok(Some(Self {
            dir,
            token: None,
            lock: Arc::new(lock),
        }))
    }

    pub fn check_files(&self) -> Result<()> {
        for name in DB_NAMES {
            for suffix in ["", "-wal", "-shm", "-journal"] {
                private::exists(&self.dir.join(format!("{name}{suffix}")), false)?;
            }
        }
        private::exists(&self.dir.join("agent.json"), false)?;
        Ok(())
    }

    pub fn ledger_path(&self) -> PathBuf {
        self.dir.join(DB_NAMES[0])
    }

    pub fn publish(&mut self, home: &Path, args: &Args, port: u16) -> Result<String> {
        self.lock.verify()?;
        let mut bytes = [0u8; 32];
        getrandom::fill(&mut bytes)?;
        let token = URL_SAFE_NO_PAD.encode(bytes);
        let descriptor = json!({
            "pid":std::process::id(), "api_version":1, "port":port, "token":token,
            "codex_home":home, "started_at":chrono::Utc::now().to_rfc3339(),
            "process_owner":if args.parent_pid.is_some() {"transient"} else {"background"},
            "parent_pid":args.parent_pid, "launch_id":args.launch_id
        });
        private::write(&self.dir.join("agent.json"), &descriptor)?;
        self.token = Some(token.clone());
        Ok(token)
    }

    pub fn unpublish(&mut self) -> Result<()> {
        let Some(token) = self.token.as_deref() else {
            return Ok(());
        };
        let path = self.dir.join("agent.json");
        if let Some(bytes) = private::read(&path)? {
            let current: Value = serde_json::from_slice(&bytes)?;
            if current["token"] == token {
                fs::remove_file(path)?;
            }
        }
        self.token = None;
        Ok(())
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        let _ = self.unpublish();
    }
}

/// No directory or lock may be created under a missing home. This branch
/// can remove only the separately admitted, unchanged settings file.
pub fn reset_detached(backend: &dyn Backend, settings: &Settings, path: &Path) -> Result<Value> {
    let home = &settings.codex_home;
    ensure!(!path.starts_with(home), "settings inside missing home");
    backend.admit_settings(path)?;
    backend.admit(home, path)?;
    let mut removed = Vec::new();
    if private::exists(path, false)? {
        ensure!(
            Settings::load(path, None)? == *settings,
            "settings changed before reset"
        );
        ensure!(
            home.symlink_metadata()
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound),
            "home changed before reset"
        );
        fs::remove_file(path)?;
        removed.push(path);
    }
    Ok(json!({"codex_home":home,"removed_settings":true,"removed":removed}))
}

pub fn reset(home: &Path, settings: Option<&Path>) -> Result<Value> {
    let owner = Owner::acquire(home)?.ok_or_else(|| anyhow::anyhow!("collector still running"))?;
    owner.check_files()?;
    let _refresh = usage_ledger::try_lock_refresh(&owner.ledger_path())?;
    let mut paths = Vec::new();
    for db in DB_NAMES {
        for suffix in ["", "-wal", "-shm", "-journal"] {
            paths.push(owner.dir.join(format!("{db}{suffix}")));
        }
    }
    // Explicit reset retires the active binding, never a recovery snapshot.
    paths.push(owner.dir.join(usage_ledger::ROLLOUT_RECEIPT));
    paths.push(owner.dir.join("agent.json"));
    let rebuilds = owner.dir.join("rebuilds");
    let staging = private::exists(&rebuilds, true)?;
    if staging {
        for entry in fs::read_dir(&rebuilds)? {
            let path = entry?.path();
            let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
            ensure!(
                (name.starts_with("accounting-v2-") || name.starts_with("staging."))
                    && [
                        ".sqlite3",
                        ".sqlite3-wal",
                        ".sqlite3-shm",
                        ".sqlite3-journal"
                    ]
                    .iter()
                    .any(|s| name.ends_with(s)),
                "refusing reset with unrecognized rebuild state"
            );
            paths.push(path);
        }
    }
    if let Some(path) = settings {
        paths.push(path.to_owned());
    }
    // Preflight the complete allowlist before deleting any state. Keep the
    // stable lock inode so a second owner cannot lock a different file.
    let mut removed = Vec::new();
    for path in paths {
        if private::exists(&path, false)? {
            removed.push(path);
        }
    }
    owner.lock.verify()?;
    for path in &removed {
        fs::remove_file(path)?;
    }
    if staging {
        fs::remove_dir(&rebuilds)?;
        removed.push(rebuilds);
    }
    Ok(json!({"codex_home":home,"removed_settings":settings.is_some(),"removed":removed}))
}
