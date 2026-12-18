//! Bind one launch or control to the selection it observed. Automatic startup
//! may initialize absent settings, but never republishes an existing file.
use crate::{
    Backend, private,
    settings::{self, Settings},
};
use anyhow::{Context, Result, ensure};
use std::{
    fs::File,
    path::{Path, PathBuf},
};
use usage_profile::managed;

const CHANGED: &str = "CODEX_HOME changed; check the selected home and retry";

pub(crate) struct Selection {
    original: Option<Vec<u8>>,
    previous: PathBuf,
    expected: bool,
    managed: bool,
}

fn same_home(a: &Path, b: &Path, path: &Path, managed: bool) -> Result<bool> {
    if a == b {
        return Ok(true);
    }
    if !managed {
        return Ok(false);
    }
    // Do not lowercase paths: distinct names can coexist on a case-sensitive
    // volume. Both spellings must pass the no-link policy independently.
    let id = managed::home(a, path)?;
    Ok(id.is_some() && managed::home(b, path)? == id)
}

impl Selection {
    pub fn load(
        path: &Path,
        expected: Option<&Path>,
        target: Option<&Path>,
        managed: bool,
    ) -> Result<(Settings, Self)> {
        let original = private::read(path)?;
        let expected = expected
            .map(|p| settings::absolute(p, managed))
            .transpose()?;
        let fallback = expected.as_deref().or(target);
        let mut settings = Settings::from_file(original.as_deref(), fallback, managed)?;
        let previous = settings.codex_home.clone();
        if let Some(home) = &expected {
            ensure!(same_home(&previous, home, path, managed)?, CHANGED);
        }
        if let Some(target) = target {
            settings.codex_home = settings::absolute(target, managed)?;
        }
        Ok((
            settings,
            Self {
                original,
                previous,
                expected: expected.is_some(),
                managed,
            },
        ))
    }

    /// Compare the complete input under the same lock used by settings POSTs.
    /// Keep this guard through adoption and descriptor publication, not capture.
    pub fn lock(&self, backend: &dyn Backend, path: &Path) -> Result<Option<File>> {
        if !self.managed {
            return Ok(None);
        }
        backend.admit_settings(path)?;
        let lock = private::lock_settings(path)?;
        backend.admit_settings(path)?;
        ensure!(private::read(path)? == self.original, CHANGED);
        Ok(Some(lock))
    }

    pub fn startup(
        self,
        backend: &dyn Backend,
        path: &Path,
        settings: &Settings,
    ) -> Result<Option<File>> {
        if !self.managed {
            return Ok(None);
        }
        backend.admit(&settings.codex_home, path)?;
        // A direct CLI run without a settings file uses its environment. Do
        // not create a configuration directory just to lock absent settings.
        if !self.expected && self.original.is_none() {
            ensure!(private::read(path)?.is_none(), CHANGED);
            return Ok(None);
        }
        let lock = self.lock(backend, path)?;
        if self.original.is_none() {
            private::publish(path, &serde_json::json!(settings), false)?;
        }
        Ok(lock)
    }

    pub fn change(self, backend: &dyn Backend, path: &Path, settings: &Settings) -> Result<()> {
        let _lock = self.lock(backend, path)?;
        // A different window could have acquired the previous collector after
        // the editor's last descriptor check. Do not switch underneath it.
        let previous_state = self.previous.join(".codex-usage");
        let _owner = if self.managed
            && !same_home(&self.previous, &settings.codex_home, path, true)?
            && managed::home(&self.previous, path)?.is_some()
            && private::exists(&previous_state, true)?
        {
            Some(
                usage_ledger::CollectorLock::try_acquire(&previous_state)?
                    .context("previous collector is still running")?,
            )
        } else {
            None
        };
        backend.admit(&settings.codex_home, path)?;
        private::publish(path, &serde_json::json!(settings), self.original.is_some())
    }
}

pub fn matches_current(path: &Path, current: &Settings, managed: bool) -> Result<bool> {
    let mut saved = Settings::from_file(private::read(path)?.as_deref(), None, managed)?;
    if same_home(&saved.codex_home, &current.codex_home, path, managed)? {
        saved.codex_home.clone_from(&current.codex_home);
    }
    Ok(saved == *current)
}
