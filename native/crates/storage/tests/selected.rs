mod support;

use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    thread,
    time::{Duration, Instant},
};
use support::*;
use usage_storage::{Jobs, Selection, selectable_snapshot, snapshot};

fn terminal(jobs: &Jobs, home: &Path, selection: Selection) -> Value {
    let (ticket, status) = jobs.start_selected(home, selection).unwrap();
    let id = status["operation_id"].as_str().unwrap();
    assert_eq!(status["kind"], "companion-storage-analysis");
    assert!(jobs.status(id).is_err());
    assert!(jobs.cancel(id).is_err());
    let other = Jobs::default();
    assert!(ticket.status(&other).is_err());
    assert!(ticket.cancel(&other).is_err());
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ticket.finished() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(2));
    }
    let result = ticket.status(jobs).unwrap();
    assert_eq!(ticket.cancel(jobs).unwrap(), result);
    result
}

fn changed(status: Value) {
    assert_eq!(status["state"], "failed");
    assert!(
        status["error"]
            .as_str()
            .unwrap()
            .starts_with("StorageSelectionChanged:")
    );
    assert_eq!(status["progress"], json!({}));
    assert_eq!(status["result"], json!({}));
}

fn root(cwd: &str, project: &str) -> Value {
    json!({"id":"r","cwd":cwd,"git":{"repository_url":format!("git@github.com:Org/{project}.git")}})
}

fn child(id: &str, parent: &str) -> Value {
    json!({"id":id,"source":{"subagent":{"thread_spawn":{"parent_thread_id":parent}}}})
}

#[test]
fn equal_file_counts_do_not_authorize_a_different_tree() {
    let temp = home();
    let h = temp.path();
    let jobs = Jobs::default();
    let original = root("/alias/one", "repo");
    let path = task(h, "sessions/main", original.clone());
    task(h, "sessions/direct", child("d", "r"));
    task(h, "sessions/leaf", child("leaf", "d"));
    let (_, mut choices) = selectable_snapshot(h, &["Org/Repo".into()]).unwrap();
    let selection = choices.remove("r").unwrap();
    let reject = || changed(terminal(&jobs, h, selection.clone()));

    task(h, "sessions/main", root("/alias/changed", "repo"));
    reject();
    task(h, "sessions/main", root("/alias/one", "different"));
    reject();
    task(h, "sessions/main", original);
    task(h, "sessions/leaf", child("leaf", "r"));
    reject();
    task(h, "sessions/leaf", child("other", "d"));
    reject();
    task(h, "sessions/leaf", child("leaf", "d"));
    let moved = h.join("sessions/renamed.jsonl");
    fs::rename(&path, &moved).unwrap();
    reject();
    fs::create_dir(h.join("archived_sessions")).unwrap();
    fs::rename(&moved, h.join("archived_sessions/main.jsonl")).unwrap();
    reject();
    assert_eq!(
        snapshot(h, &[]).unwrap()["task_trees"][0]["analysis_status"],
        "not_analyzed"
    );
    assert!(db(h).is_file());
    fs::rename(h.join("archived_sessions/main.jsonl"), &path).unwrap();
    append(&path, "{\"type\":\"compacted\"}\n");
    let result = terminal(&jobs, h, selection);
    assert_eq!(result["state"], "completed");
    assert_eq!(result["result"]["analysis"]["full_scans"], 3);
    assert_eq!(result["result"]["task_tree"]["compacted_record_count"], 1);
}

#[test]
fn scope_uses_current_whole_trees_including_alias_matches_only() {
    let temp = home();
    let h = temp.path();
    let jobs = Jobs::default();
    let path = task(h, "sessions/r", root("/alias/one", "repo"));
    task(h, "sessions/sub", child("sub", "r"));
    task(
        h,
        "sessions/excluded",
        json!({"id":"elsewhere","cwd":"/another"}),
    );
    let keys = ["/alias/one".to_owned()];
    let (page, mut selections) = jobs.selectable_snapshot(h, &keys).unwrap();
    assert_eq!(page, snapshot(h, &keys).unwrap());
    assert_eq!(selections.len(), 1);
    append(&path, "{\"type\":\"compacted\"}\n");
    task(h, "sessions/peer", json!({"id":"peer","cwd":"/alias/one"}));
    let done = terminal(&jobs, h, selections.remove("r").unwrap());
    assert_eq!(done["result"]["analysis"]["files_total"], 2);
    let fresh = snapshot(h, &keys).unwrap();
    let trees = fresh["task_trees"].as_array().unwrap();
    assert_eq!(trees.len(), 2);
    let tree = trees.iter().find(|t| t["root_task_id"] == "r").unwrap();
    assert_eq!(tree, &done["result"]["task_tree"]);
    assert!(tree["share"].as_f64().unwrap() < 1.);
    let peer = trees.iter().find(|t| t["root_task_id"] == "peer").unwrap();
    assert_eq!(peer["analysis_status"], "not_analyzed");
}

#[test]
fn wrong_home_is_rejected_before_metadata_refresh() {
    let first = home();
    let second = home();
    for root in [&first, &second] {
        task(root.path(), "sessions/r", json!({"id":"r"}));
    }
    let (_, mut selections) = selectable_snapshot(first.path(), &[]).unwrap();
    let jobs = Jobs::default();
    changed(terminal(
        &jobs,
        second.path(),
        selections.remove("r").unwrap(),
    ));
    assert!(!second.path().join(".codex-usage").exists());
    jobs.stop();
    assert!(jobs.selectable_snapshot(second.path(), &[]).is_err());
}
