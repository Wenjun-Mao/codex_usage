//! Choose exactly once, without opening profile state for --sqlite-runtime.
//! Even an empty or invalid selector keeps the process in isolated mode.
use anyhow::{Context, Result, ensure};
use std::{
    env,
    path::{Path, PathBuf},
    sync::OnceLock,
};
use usage_profile::{PROFILE, Sandbox, TEMP, managed};

pub(crate) struct Profile {
    managed: bool,
    sandbox: OnceLock<Sandbox>,
    settings: OnceLock<PathBuf>,
    home: OnceLock<(PathBuf, Option<managed::DirectoryId>)>,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            managed: cfg!(feature = "marketplace")
                && env::var_os(TEMP).is_none()
                && env::var_os(PROFILE).is_none(),
            sandbox: OnceLock::new(),
            settings: OnceLock::new(),
            home: OnceLock::new(),
        }
    }
}

impl Profile {
    pub fn managed(&self) -> bool {
        self.managed
    }

    fn sandbox(&self) -> Result<&Sandbox> {
        if self.sandbox.get().is_none() {
            let _ = self.sandbox.set(Sandbox::load()?);
        }
        self.sandbox.get().context("missing native profile")
    }

    pub fn settings(&self, path: &Path) -> Result<()> {
        if self.managed {
            managed::settings(path)?;
            ensure!(
                self.settings.get_or_init(|| path.into()) == path,
                "collector settings path changed"
            );
            return Ok(());
        }
        let scope = self.sandbox()?;
        if scope.is_persistent() {
            ensure!(
                path == scope.root().join("settings/settings.json"),
                "use the profile's settings"
            );
        }
        scope.require(path)
    }

    pub fn admit(&self, home: &Path, settings: &Path) -> Result<()> {
        self.settings(settings)?;
        if self.managed {
            let identity = managed::home(home, settings)?;
            // Inspect the original components before resolving case on APFS/NTFS.
            // A link to an otherwise valid home is not a grant to use its target.
            let canonical = if identity.is_some() {
                let actual = usage_profile::canonical(home)?;
                if actual != home {
                    ensure!(
                        managed::home(&actual, settings)? == identity,
                        "collector home changed"
                    );
                }
                actual
            } else {
                home.to_owned()
            };
            let (bound, original) = self.home.get_or_init(|| (canonical.clone(), identity));
            ensure!(
                bound == &canonical && *original == identity,
                "collector home changed"
            );
        } else {
            self.sandbox()?.profile(home)?;
            self.sandbox()?.probe()?;
        }
        Ok(())
    }

    pub fn check_home(&self, home: &Path) -> Result<()> {
        if self.managed {
            let (bound, original) = self.home.get().context("unadmitted home")?;
            ensure!(bound == home && original.is_some(), "unadmitted home");
            let settings = self.settings.get().context("missing settings path")?;
            ensure!(
                managed::home(home, settings)? == *original,
                "collector home changed"
            );
            Ok(())
        } else {
            self.sandbox()?.profile(home)
        }
    }

    pub fn project_root(&self, home: &Path) -> Result<PathBuf> {
        if self.managed {
            Ok(managed::project_root(home))
        } else {
            Ok(self.sandbox()?.root().into())
        }
    }

    pub fn import_root(&self, home: &Path) -> Result<PathBuf> {
        if self.managed {
            managed::import_root(home)
        } else {
            Ok(self.sandbox()?.root().into())
        }
    }

    pub fn probe(&self, home: &Path) -> Result<usage_probe::Probe> {
        if self.managed {
            Ok(usage_probe::Probe::discover(home))
        } else {
            Ok(usage_probe::Probe::run(
                home,
                self.sandbox()?.probe()?.as_deref(),
            ))
        }
    }

    pub fn audit(&self, path: &Path, home: &Path) -> Result<()> {
        if self.managed {
            managed::audit(
                path,
                self.settings.get().context("missing settings path")?,
                home,
            )
        } else {
            self.sandbox()?.require(path)
        }
    }
}
