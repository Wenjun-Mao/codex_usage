//! Private, observation-bound selections. No membership or source identifier
//! belongs in the companion's wire format.
use crate::{insights, inventory};
use anyhow::Result;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, atomic::AtomicBool},
};

#[derive(Clone)]
pub struct Selection {
    pub(crate) home: Arc<Path>,
    pub(crate) root: Arc<str>,
    pub(crate) keys: Arc<[String]>,
    membership: [u8; 32],
}

#[derive(Debug)]
pub(crate) struct SelectionChanged;

impl std::fmt::Display for SelectionChanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Selected tree membership changed")
    }
}
impl std::error::Error for SelectionChanged {}

// Same tuple as storage_selection.tree_membership. Paths are unique, so
// sorting by path orders the whole tuple. Compact JSON is private to Rust.
// Size, timestamps and diagnostics are intentionally NOT selection identity.
fn membership(tree: &insights::Tree<'_>, cancel: &AtomicBool) -> Result<[u8; 32]> {
    let mut entries = tree.entries.clone();
    entries.sort_unstable_by_key(|e| e.source.path.as_os_str());
    let mut hash = Sha256::new();
    for entry in entries {
        crate::check(cancel)?;
        let m = &entry.meta;
        serde_json::to_writer(
            &mut hash,
            &(
                &entry.source.path,
                &m.id,
                &m.parent,
                if m.child { "subagent" } else { "root" },
                if entry.source.active {
                    "active"
                } else {
                    "archived"
                },
                &m.project.key,
                &m.project.aliases,
            ),
        )?;
    }
    Ok(hash.finalize().into())
}

impl Selection {
    pub(crate) fn validate(&self, tree: &insights::Tree<'_>, cancel: &AtomicBool) -> Result<()> {
        if tree.id != self.root.as_ref() || membership(tree, cancel)? != self.membership {
            return Err(SelectionChanged.into());
        }
        Ok(())
    }
}

/// Both outputs derive from one inventory, including trees on later pages.
pub type SelectableSnapshot = (Value, HashMap<String, Selection>);

pub fn selectable_snapshot(home: &Path, project_keys: &[String]) -> Result<SelectableSnapshot> {
    load(home, project_keys, &AtomicBool::new(false))
}

pub(crate) fn load(
    home: &Path,
    project_keys: &[String],
    cancel: &AtomicBool,
) -> Result<SelectableSnapshot> {
    crate::check(cancel)?;
    let home = Arc::<Path>::from(inventory::canonical(home)?);
    let inventory = inventory::load(&home, cancel, inventory::Mode::Snapshot)?;
    crate::check(cancel)?;
    let keys = Arc::<[String]>::from(project_keys);
    let trees = insights::scoped(&inventory, &keys);
    let mut selections = HashMap::with_capacity(trees.len());
    for tree in &trees {
        selections.insert(
            tree.id.clone(),
            Selection {
                home: home.clone(),
                root: tree.id.as_str().into(),
                keys: keys.clone(),
                membership: membership(tree, cancel)?,
            },
        );
    }
    Ok((insights::render(&inventory, &trees)?, selections))
}
