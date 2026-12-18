use crate::{
    cache, insights,
    inventory::{self, Entry},
    scan::{self, Outcome, Scanned},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    cmp::Reverse,
    path::Path,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
};

/// The legacy synchronous storage-analyze JSON envelope.
pub fn analyze(home: &Path, tree_id: &str) -> Result<Value> {
    analyze_with_progress(home, tree_id, |_| {})
}

pub fn analyze_with_progress(
    home: &Path,
    tree_id: &str,
    mut progress: impl FnMut(Value),
) -> Result<Value> {
    run(
        home,
        tree_id,
        &Control::default(),
        &mut progress,
        Report::Cli,
    )
}

pub(crate) enum Report<'a> {
    Cli,
    Counts,
    Selected(&'a crate::Selection),
}

#[derive(Default)]
pub(crate) struct Control {
    pub cancel: AtomicBool,
    pub committed: Mutex<bool>,
}

impl Control {
    pub fn request_cancel(&self) {
        let guard = self.committed.lock().unwrap();
        if !*guard {
            self.cancel.store(true, Ordering::Release);
        }
    }
}

pub(crate) fn run(
    home: &Path,
    tree_id: &str,
    control: &Control,
    progress: &mut impl FnMut(Value),
    report: Report<'_>,
) -> Result<Value> {
    let home = inventory::canonical(home)?;
    crate::check(&control.cancel)?;
    if let Report::Selected(selection) = report
        && selection.home.as_ref() != home
    {
        return Err(crate::selection::SelectionChanged.into());
    }
    let mode = if matches!(report, Report::Cli) {
        inventory::Mode::Cli
    } else {
        inventory::Mode::Job
    };
    let mut inventory = inventory::load(&home, &control.cancel, mode)?;
    let mut trees = insights::groups(&inventory);
    let index = trees
        .iter()
        .position(|t| t.id == tree_id)
        .context("Task tree not found")?;
    // Validate the unfiltered tree at dequeue, before even an unchanged
    // checkpoint is accepted. A changed project must not hide a mismatch.
    let corpus = if let Report::Selected(selection) = report {
        let tree = &trees[index];
        selection.validate(tree, &control.cancel)?;
        let keys = insights::scope(&selection.keys);
        ensure!(tree.selected(&keys), "Selected tree outside project scope");
        trees
            .iter()
            .filter(|t| t.selected(&keys))
            .flat_map(|t| &t.entries)
            .map(|e| e.source.stamp.size)
            .sum()
    } else if matches!(report, Report::Cli) {
        inventory.files.iter().map(|e| e.source.stamp.size).sum()
    } else {
        0
    };
    let mut tree = trees.swap_remove(index);
    drop(trees);
    crate::check(&control.cancel)?;
    tree.entries.sort_by_cached_key(|e| {
        (
            Reverse(e.estimate()),
            crate::project::fold(&e.source.path.to_string_lossy()),
        )
    });
    let workers = tree
        .entries
        .len()
        .min(4)
        .min(thread::available_parallelism().map_or(1, usize::from));
    let results = execute(&tree.entries, workers, &control.cancel, progress)?;
    let count = |outcome| results.iter().filter(|(_, r)| r.outcome == outcome).count();
    let unchanged = count(Outcome::Unchanged);
    let summary = json!({
        "tree_id":tree_id,"files_total":results.len(),"files_analyzed":results.len()-unchanged,
        "files_unchanged":unchanged,"files_appended":count(Outcome::Append),
        "full_scans":count(Outcome::Full)+count(Outcome::Fallback),
        "append_fallbacks":count(Outcome::Fallback),
        "source_bytes_read":results.iter().map(|(_,s)|s.read).sum::<u64>(),
        "worker_count":workers
    });
    cache::publish(&home, &results, &control.cancel, &control.committed)?;
    if matches!(report, Report::Counts) {
        return Ok(summary);
    }
    // Bind findings to the scanned snapshot, not a second filesystem walk.
    let mut updates: std::collections::HashMap<_, _> = results
        .into_iter()
        .map(|(e, s)| (e.source.path.clone(), s.diagnostic))
        .collect();
    for entry in &mut inventory.files {
        if let Some(d) = updates.remove(&entry.source.path) {
            entry.diagnostic = Some(d);
        }
    }
    let selected = insights::groups(&inventory)
        .into_iter()
        .find(|t| t.id == tree_id)
        .context("Selected tree unavailable")?
        .payload(&inventory, corpus);
    Ok(json!({"schema_version":1,"analysis":summary,"task_tree":selected}))
}

fn execute<'a>(
    entries: &[&'a Entry],
    workers: usize,
    cancel: &AtomicBool,
    progress: &mut impl FnMut(Value),
) -> Result<Vec<(&'a Entry, Scanned)>> {
    let total = entries.iter().map(|e| e.estimate()).sum::<u64>();
    let next = AtomicUsize::new(0);
    let failed = AtomicBool::new(false);
    thread::scope(|scope| {
        let (tx, rx) = mpsc::sync_channel(workers);
        for _ in 0..workers {
            let tx = tx.clone();
            let (next, failed) = (&next, &failed);
            thread::Builder::new()
                .name("storage-scan".into())
                .spawn_scoped(scope, move || {
                    while !failed.load(Ordering::Relaxed) && !cancel.load(Ordering::Acquire) {
                        let Some(&entry) = entries.get(next.fetch_add(1, Ordering::Relaxed)) else {
                            break;
                        };
                        let scan = scan::scan(entry, cancel, failed);
                        if scan.is_err() {
                            failed.store(true, Ordering::Relaxed);
                        }
                        if tx.send((entry, scan)).is_err() {
                            break;
                        }
                    }
                })?;
        }
        drop(tx);
        let mut bytes = 0u64;
        let mut results = Vec::with_capacity(entries.len());
        for (entry, result) in rx {
            let scan = result?;
            bytes = bytes
                .checked_add(scan.read)
                .context("Storage read counter overflow")?;
            results.push((entry, scan));
            progress(
                json!({"phase":"analyzing","completed_files":results.len(),"total_files":entries.len(),
                "completed_bytes":bytes,"total_bytes":total,"path":entry.source.path}),
            );
        }
        crate::check(cancel)?;
        ensure!(
            results.len() == entries.len(),
            "Storage analysis incomplete"
        );
        Ok(results)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancel_on_last_progress_leaves_no_new_diagnostics() {
        let temp = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let root = temp.path().join("sessions");
        std::fs::create_dir(&root).unwrap();
        for index in 0..12 {
            let path = root.join(format!("{index}.jsonl"));
            std::fs::write(
                path,
                "{\"type\":\"session_meta\",\"payload\":{\"id\":\"tree\"}}\n",
            )
            .unwrap();
        }
        let control = Control::default();
        let (_, mut selections) = crate::selectable_snapshot(temp.path(), &[]).unwrap();
        let selection = selections.remove("tree").unwrap();
        let mut events = 0;
        let result = run(
            temp.path(),
            "tree",
            &control,
            &mut |event| {
                events += 1;
                if event["completed_files"] == 12 {
                    control.request_cancel();
                }
            },
            Report::Selected(&selection),
        );
        assert_eq!(events, 12);
        assert!(result.is_err());
        let tree = &crate::snapshot(temp.path(), &[]).unwrap()["task_trees"][0];
        assert_eq!(tree["analysis_status"], "not_analyzed");
        let completed = analyze(temp.path(), "tree").unwrap();
        assert_eq!(completed["analysis"]["full_scans"], 12);
        assert!((1..=4).contains(&completed["analysis"]["worker_count"].as_u64().unwrap()));
    }
}
