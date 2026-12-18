//! Current physical JSONL inventory and opt-in selected-tree diagnostics.
//! Neither operation needs a usage ledger or infers a home from the environment.
#![recursion_limit = "256"]

mod analysis;
mod cache;
mod content;
mod insights;
mod inventory;
mod jobs;
mod metadata;
mod project;
mod scan;
mod selection;

use anyhow::Result;
use serde_json::Value;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

pub use analysis::{analyze, analyze_with_progress};
pub use jobs::{Jobs, QueueFull, SelectedJob};
pub use selection::{SelectableSnapshot, Selection, selectable_snapshot};

pub fn snapshot(home: &Path, project_keys: &[String]) -> Result<Value> {
    let home = inventory::canonical(home)?;
    let inventory = inventory::load(&home, &AtomicBool::new(false), inventory::Mode::Snapshot)?;
    insights::snapshot(&inventory, project_keys)
}

fn check(cancel: &AtomicBool) -> Result<()> {
    anyhow::ensure!(
        !cancel.load(Ordering::Acquire),
        "Storage analysis cancelled"
    );
    Ok(())
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, false)
}
