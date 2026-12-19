//! Look up physical pages only under the two admitted rollout directories.
//! Do not follow a path supplied by a ledger row or by history_base.
use crate::{
    inventory::{Physical, Source, Stamp},
    project,
};
use anyhow::{Context, Result, ensure};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};
use walkdir::WalkDir;

pub(super) struct Index {
    paths: HashMap<String, Option<PathBuf>>,
    pub home: PathBuf,
    pub root: PathBuf,
}

impl Index {
    pub fn load(home: &Path, root: &Path) -> Result<Self> {
        let mut paths = HashMap::new();
        for dir in ["sessions", "archived_sessions"] {
            let folder = home.join(dir);
            if !folder.try_exists()? {
                continue;
            }
            ensure!(folder.symlink_metadata()?.is_dir(), "unowned folder");
            for item in WalkDir::new(folder)
                .follow_root_links(false)
                .follow_links(false)
            {
                let item = item?;
                let path = item.path();
                let plain = match path.extension().and_then(|s| s.to_str()) {
                    Some("zst") => path.with_extension(""),
                    Some("jsonl") => path.to_path_buf(),
                    _ => continue,
                };
                if let Some(id) = Physical::parse(&plain) {
                    // Even a shorter replica must not silently switch the owner.
                    paths
                        .entry(id.physical)
                        .and_modify(|p| *p = None)
                        .or_insert_with(|| Some(path.to_path_buf()));
                }
            }
        }
        Ok(Self {
            paths,
            home: home.into(),
            root: root.into(),
        })
    }

    pub fn page(&self, physical: &str) -> Result<Source> {
        let path = self
            .paths
            .get(&physical.to_ascii_lowercase())
            .and_then(Option::as_ref)
            .context("missing or ambiguous archive page")?;
        ensure!(
            project::checked(&self.home, path).as_ref() == Some(path),
            "unowned page"
        );
        let plain = if path.extension().is_some_and(|s| s == "zst") {
            path.with_extension("")
        } else {
            path.clone()
        };
        let stamp = Stamp::path(path, &path.symlink_metadata()?)?;
        let active = path.starts_with(self.home.join("sessions"));
        Ok(Source {
            id: Physical::parse(&plain),
            path: path.clone(),
            project_root: self.root.clone(),
            storage: if active { "active" } else { "archived" },
            dir: self.home.join(if active {
                "sessions"
            } else {
                "archived_sessions"
            }),
            stamp,
            compressed: None,
        })
    }

    pub fn verify(&self, pins: &[Source]) -> Result<()> {
        let current = Self::load(&self.home, &self.root)?;
        for old in pins {
            let source = current.page(&old.id.as_ref().context("missing identity")?.physical)?;
            ensure!(
                source.path == old.path && source.stamp == old.stamp,
                "archive changed"
            );
        }
        Ok(())
    }
}
