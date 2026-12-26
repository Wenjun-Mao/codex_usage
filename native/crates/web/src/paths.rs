use anyhow::{Context, Result, ensure};
use std::path::{Component, Path, PathBuf};

pub const DATA: &str = ".codex-usage";
pub const LEDGER: &str = "usage-ledger.sqlite3";

pub struct Home {
    pub path: PathBuf,
    pub combined: bool,
    pub mac: bool,
}

pub(super) fn valid_id(prefix: &str, name: &str) -> bool {
    name.strip_prefix(prefix).is_some_and(|suffix| {
        suffix.len() == 32
            && suffix
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

/// The launcher chooses the private root. Neither stdin nor the state/source
/// arguments may redirect access through an ancestor link or a parent segment.
pub struct Sandbox {
    root: PathBuf,
    canonical: PathBuf,
}

impl Sandbox {
    pub fn new(root: PathBuf) -> Result<Self> {
        ensure!(
            root.is_absolute() && root.parent().is_some(),
            "expected a private sandbox"
        );
        ensure!(
            root.symlink_metadata()?.is_dir(),
            "invalid sandbox directory"
        );
        let canonical = root.canonicalize()?;
        ensure!(canonical.parent().is_some(), "invalid sandbox root");
        Ok(Self { root, canonical })
    }

    /// Validate an argument without opening it. A retained copy must stay
    /// usable even when the configured source is no longer present.
    pub fn within(&self, path: &Path) -> Result<PathBuf> {
        let relative = path
            .strip_prefix(&self.root)
            .or_else(|_| path.strip_prefix(&self.canonical))
            .context("path outside review sandbox")?;
        ensure!(
            relative
                .components()
                .all(|c| matches!(c, Component::Normal(_))),
            "invalid path component"
        );
        Ok(self.canonical.join(relative))
    }

    pub fn checked(&self, path: &Path) -> Result<PathBuf> {
        let target = self.within(path)?;
        let mut checked = self.canonical.clone();
        for name in target.strip_prefix(&self.canonical)?.iter() {
            checked.push(name);
            let meta = checked.symlink_metadata()?;
            ensure!(meta.is_dir() || meta.is_file(), "unsupported review path");
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                ensure!(
                    meta.file_attributes() & 0x400 == 0,
                    "unexpected reparse point"
                );
            }
        }
        ensure!(checked.canonicalize()? == checked, "review path changed");
        Ok(checked)
    }

    pub fn home(&self, state: &Path, generation: &str) -> Result<Home> {
        let mac = valid_id("snapshot-", generation);
        let peers = usage_profile::peers::keys()?;
        let member = generation.split_once('/').and_then(|(folder, host)| {
            (valid_id("fleet-", folder) && (host == "all" || peers.iter().any(|peer| peer == host)))
                .then_some(host)
        });
        ensure!(mac || member.is_some(), "invalid review snapshot name");
        let path = self.checked(&state.join(generation))?;
        ensure!(path.is_dir(), "invalid review snapshot directory");
        Ok(Home {
            path,
            mac,
            combined: member == Some("all"),
        })
    }

    pub fn database(&self, home: &Home) -> Result<PathBuf> {
        let path = self.checked(&home.path.join(DATA).join(LEDGER))?;
        ensure!(path.is_file(), "invalid snapshot database");
        Ok(path)
    }
}
