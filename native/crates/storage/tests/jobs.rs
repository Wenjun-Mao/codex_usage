mod support;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    thread,
    time::{Duration, Instant},
};
use support::*;
use usage_storage::{Jobs, analyze};

fn wait(jobs: &Jobs, id: &str, condition: impl Fn(&Value) -> bool) -> Value {
    let start = Instant::now();
    loop {
        let job = jobs.status(id).unwrap();
        if condition(&job) {
            return job;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "{job}");
        thread::sleep(Duration::from_millis(2));
    }
}

fn terminal(jobs: &Jobs, id: &str) -> Value {
    wait(jobs, id, |s| s["completed_at"] != "")
}

#[test]
fn owned_bounded_complete_and_failed_operations() {
    fn send_sync<T: Send + Sync>() {}
    send_sync::<Jobs>();
    let temp = home();
    let h = temp.path();
    task(h, "sessions/a", json!({"id":"a"}));
    let jobs = Jobs::default();
    assert!(jobs.start(h, "  ").is_err());
    let first = jobs.start(h, "a").unwrap();
    assert_eq!(first["state"], "queued");
    let id = first["operation_id"].as_str().unwrap();
    let other = Jobs::default();
    assert!(other.status(id).is_err());
    assert!(other.cancel(id).is_err());
    let done = terminal(&jobs, id);
    assert_eq!(done["kind"], "storage-analysis");
    assert_eq!(done["state"], "completed");
    assert_eq!(done["progress"]["completed_files"], 1);
    assert_eq!(done["result"]["tree_id"], "a");
    assert_eq!(done["result"]["full_scans"], 1);
    assert_eq!(jobs.cancel(id).unwrap(), done);
    for _ in 0..32 {
        let start = jobs.start(h, "../unknown").unwrap();
        let failed = terminal(&jobs, start["operation_id"].as_str().unwrap());
        assert_eq!(failed["state"], "failed");
        assert!(!failed["error"].as_str().unwrap().contains("unknown"));
    }
    assert!(jobs.status(id).is_err());
    jobs.stop();
    jobs.stop();
    assert!(jobs.start(h, "a").is_err());
}

#[test]
fn queued_and_running_cancellation_preserve_prior_checkpoint() {
    let temp = home();
    let h = temp.path();
    let p = task(h, "sessions/task", json!({"id":"a"}));
    analyze(h, "a").unwrap();
    let previous = p.metadata().unwrap().len() as i64;
    append(&p, "{\"type\":\"compacted\"}\n");
    let conn = Connection::open(db(h)).unwrap();
    // Hold the coordinator before the scans, with no sleeps to race publication.
    conn.execute_batch("BEGIN IMMEDIATE").unwrap();
    let jobs = Jobs::default();
    let first = jobs.start(h, "a").unwrap();
    let id = first["operation_id"].as_str().unwrap();
    wait(&jobs, id, |s| s["state"] == "running");
    let next = jobs.start(h, "a").unwrap();
    let pending = next["operation_id"].as_str().unwrap();
    assert_eq!(jobs.cancel(pending).unwrap()["state"], "cancelled");
    jobs.cancel(id).unwrap();
    conn.execute_batch("COMMIT").unwrap();
    assert_eq!(terminal(&jobs, id)["state"], "cancelled");
    assert_eq!(terminal(&jobs, pending)["result"], json!({}));
    jobs.stop();
    let offset: i64 = conn
        .query_row(
            "SELECT analyzed_offset FROM storage_content_diagnostics",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(offset, previous);
}
