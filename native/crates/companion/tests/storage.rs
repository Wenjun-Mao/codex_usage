use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    thread,
    time::{Duration, Instant},
};
use tempfile::TempDir;
use usage_companion::{Companion, CompanionError};
use usage_storage::Jobs;

struct Fixture {
    root: TempDir,
    service: Companion,
    jobs: Jobs,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let sessions = root.path().join("sessions");
        fs::create_dir(&sessions).unwrap();
        for (id, n) in [("SECRET_A", 500), ("SECRET_B", 5000)] {
            let meta = json!({"type":"session_meta","payload":{"id":id,"cwd":format!("/SECRET_HOME/{id}"),"title":"SECRET_TITLE"}});
            let compact = json!({"type":"compacted","payload":{"message":"SECRET".repeat(n)}});
            fs::write(
                sessions.join(format!("{id}.jsonl")),
                format!("{meta}\n{compact}\n"),
            )
            .unwrap();
        }
        Self {
            root,
            service: Companion::default(),
            jobs: Jobs::default(),
        }
    }
    fn home(&self) -> &Path {
        self.root.path()
    }
    fn get(&self, q: Value) -> Value {
        let v = self
            .service
            .query(self.home(), &Value::Null, &q, &self.jobs)
            .unwrap();
        let text = v.to_string();
        for key in [
            "SECRET",
            "path",
            "root_task_id",
            "project_key",
            "metadata_diagnostics",
            "title",
            "operation_id",
            self.home().to_str().unwrap(),
        ] {
            assert!(!text.contains(key), "{key} escaped");
        }
        v
    }
    fn reject(&self, q: Value, code: &str) {
        let e = self
            .service
            .query(self.home(), &Value::Null, &q, &self.jobs)
            .unwrap_err();
        assert_eq!(e.downcast_ref::<CompanionError>().unwrap().code, code);
    }

    fn start(&self, page: &Value) -> Value {
        let row = &page["data"]["rows"][0];
        let started = self.get(
            json!({"kind":"storage_start","snapshot_id":page["snapshot_id"],"tree_id":row["id"]}),
        );
        assert_eq!(started["schema_version"], 1);
        assert_eq!(started["data"]["state"], "queued");
        assert_eq!(started["data"]["snapshot_id"], page["snapshot_id"]);
        assert_eq!(started["data"]["tree_id"], row["id"]);
        assert!(started.get("cancellation_requested").is_none());
        assert!(started["data"]["result"].is_null());
        started["data"]["job_id"].clone()
    }

    fn wait(&self, id: &Value, until: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let result = self.get(json!({"kind":"storage_job","job_id":id}));
            assert_eq!(result["cancellation_requested"], false);
            if until(&result["data"]) {
                return result;
            }
            assert!(Instant::now() < deadline, "{result}");
            thread::sleep(Duration::from_millis(2));
        }
    }

    fn terminal(&self, id: &Value) -> Value {
        self.wait(id, |data| data["completed_at"] != "")
    }
}

#[test]
fn controls_reject_foreign_ids() {
    let f = Fixture::new();
    let other = f.jobs.start(f.home(), "SECRET_A").unwrap();
    for kind in ["storage_cancel", "storage_job"] {
        f.reject(
            json!({"kind":kind,"job_id":other["operation_id"]}),
            "job_unknown",
        );
        f.reject(json!({"kind":kind,"job_id":1}), "job_unknown");
        f.reject(
            json!({"kind":kind,"job_id":"x","path":"SECRET"}),
            "invalid_request",
        );
    }
    f.jobs.stop();
}

#[test]
fn inventory_and_scoped_pages() {
    let f = Fixture::new();
    let all = f.get(json!({"kind":"storage","limit":1}));
    assert_eq!(all["data"]["total_rows"], 2);
    assert_eq!(all["data"]["rows"].as_array().unwrap().len(), 1);
    assert_eq!(all["totals"]["task_tree_count"], 2);
    let first = &all["data"]["rows"][0];
    let filtered = f.get(json!({"kind":"storage","project_ids":[first["project_id"]]}));
    assert_eq!(filtered["data"]["total_rows"], 1);
    assert_eq!(filtered["totals"]["corpus_bytes"], first["total_bytes"]);
    assert_eq!(filtered["data"]["rows"][0]["share"], 1.);
    assert_eq!(filtered["data"]["rows"][0]["id"], first["id"]);
    assert_ne!(filtered["snapshot_id"], all["snapshot_id"]);
    let cursor = &all["data"]["next_cursor"];
    f.reject(
        json!({"kind":"breakdown","cursor":cursor}),
        "snapshot_expired",
    );
    f.reject(
        json!({"kind":"storage","project_ids":[first["id"]]}),
        "selection_expired",
    );
    f.reject(json!({"kind":"storage","limit":true}), "invalid_request");
    fs::remove_file(f.home().join("sessions/SECRET_A.jsonl")).unwrap();
    let next = f.get(json!({"kind":"storage","cursor":cursor}));
    assert_eq!(next["snapshot_id"], all["snapshot_id"]);
    assert_ne!(first["id"], next["data"]["rows"][0]["id"]);
    assert_eq!(next["data"]["total_rows"], 2);
    f.reject(
        json!({"kind":"storage_start","snapshot_id":filtered["snapshot_id"],
        "tree_id":next["data"]["rows"][0]["id"]}),
        "selection_expired",
    );
    f.reject(
        json!({"kind":"storage_start","snapshot_id":"absent",
        "tree_id":first["id"]}),
        "snapshot_expired",
    );
    let missing = f.terminal(&f.start(&next));
    assert_eq!(missing["data"]["error_code"], "analysis_failed");
    let completed = f.terminal(&f.start(&filtered));
    assert_eq!(completed["data"]["state"], "completed");
    assert_eq!(completed["data"]["result"]["tree"]["share"], 1.);
    assert_eq!(f.get(json!({"kind":"storage"}))["data"]["total_rows"], 1);
    assert!(!f.home().join(".codex-usage/usage-ledger.sqlite3").exists());
}

#[test]
fn scoped_result_is_frozen_across_page_and_operation_eviction() {
    let f = Fixture::new();
    let all = f.get(json!({"kind":"storage","limit":1}));
    let page = f.get(json!({"kind":"storage","cursor":all["data"]["next_cursor"]}));
    let row = &page["data"]["rows"][0];
    let filtered = f.get(json!({"kind":"storage","project_ids":[row["project_id"]]}));
    let id = f.start(&filtered);
    let done = f.terminal(&id);
    let result = &done["data"]["result"];
    assert_eq!(result["tree"]["share"], 1.);
    assert_eq!(result["tree"]["analysis_status"], "complete");
    assert_eq!(result["tree"]["project_id"], row["project_id"]);
    assert_eq!(result["tree"]["id"], row["id"]);
    assert_eq!(result["tree"]["compacted_record_count"], 1);
    assert_eq!(result["counts"]["files_total"], 1);
    assert_eq!(result["counts"].as_object().unwrap().len(), 7);
    assert_eq!(done["data"]["progress"].as_object().unwrap().len(), 4);
    let second = f.terminal(&f.start(&page));
    assert_eq!(second["data"]["result"]["tree"]["share"], row["share"]);
    assert_eq!(second["data"]["result"]["counts"]["files_unchanged"], 1);
    fs::remove_file(f.home().join("sessions/SECRET_A.jsonl")).unwrap();
    for _ in 0..8 {
        f.get(json!({"kind":"storage"}));
    }
    f.reject(
        json!({"kind":"storage_start","snapshot_id":filtered["snapshot_id"],
        "tree_id":row["id"]}),
        "snapshot_expired",
    );
    for _ in 0..32 {
        let op = f.jobs.start(f.home(), "SECRET_B").unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while f.jobs.status(op["operation_id"].as_str().unwrap()).unwrap()["completed_at"] == "" {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(2));
        }
    }
    assert_eq!(f.terminal(&id), done);
    let mut cancelled = f.get(json!({"kind":"storage_cancel","job_id":id}));
    assert_eq!(cancelled["cancellation_requested"], true);
    cancelled["cancellation_requested"] = false.into();
    assert_eq!(cancelled, done);
}

#[test]
fn commands_require_exact_owner_registry_home_and_shape() {
    let f = Fixture::new();
    let other = Fixture::new();
    let page = f.get(json!({"kind":"storage"}));
    let start = json!({"kind":"storage_start","snapshot_id":page["snapshot_id"],
        "tree_id":page["data"]["rows"][0]["id"]});
    other.reject(start.clone(), "snapshot_expired");
    let mut forged = start.clone();
    forged["membership"] = "SECRET".into();
    f.reject(forged, "invalid_request");
    f.reject(
        json!({"kind":"storage_start","snapshot_id":page["snapshot_id"],
        "tree_id":page["data"]["rows"][0]["project_id"]}),
        "selection_expired",
    );
    let id = f.start(&page);
    assert!(f.jobs.status(id.as_str().unwrap()).is_err());
    assert!(f.jobs.cancel(id.as_str().unwrap()).is_err());
    for kind in ["storage_job", "storage_cancel"] {
        let cmd = json!({"kind":kind,"job_id":id});
        for (owner, home, registry) in [
            (&other.service, f.home(), &f.jobs),
            (&f.service, other.home(), &f.jobs),
            (&f.service, f.home(), &other.jobs),
        ] {
            let err = owner.query(home, &Value::Null, &cmd, registry).unwrap_err();
            assert_eq!(
                err.downcast_ref::<CompanionError>().unwrap().code,
                "job_unknown"
            );
        }
        f.reject(
            json!({"kind":kind,"job_id":id,"snapshot_id":page["snapshot_id"]}),
            "invalid_request",
        );
    }
    assert_eq!(f.terminal(&id)["data"]["state"], "completed");
    f.jobs.stop();
    let stopped = f
        .service
        .query(f.home(), &Value::Null, &start, &f.jobs)
        .unwrap_err();
    assert_eq!(stopped.to_string(), "query_failed");
}

#[test]
fn worker_validates_after_queue_wait_and_cancellation_does_not_publish() {
    let f = Fixture::new();
    let page = f.get(json!({"kind":"storage"}));
    let db = rusqlite::Connection::open(f.home().join(".codex-usage/storage-diagnostics.sqlite3"))
        .unwrap();
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    let running = f.start(&page);
    f.wait(&running, |data| data["state"] == "running");
    let queued = f.start(&page);
    let stale = f.start(&page);
    let cancelled = f.get(json!({"kind":"storage_cancel","job_id":queued}));
    assert_eq!(cancelled["cancellation_requested"], true);
    assert_eq!(cancelled["data"]["state"], "cancelled");
    let child = json!({"type":"session_meta","payload":{"id":"SECRET_CHILD",
        "source":{"subagent":{"thread_spawn":{"parent_thread_id":"SECRET_B"}}}}});
    fs::write(f.home().join("sessions/child.jsonl"), format!("{child}\n")).unwrap();
    thread::scope(|scope| {
        let inventory = scope.spawn(|| f.get(json!({"kind":"storage"})));
        assert_eq!(
            f.get(json!({"kind":"storage_job","job_id":stale}))["data"]["state"],
            "queued"
        );
        assert_eq!(
            f.get(json!({"kind":"storage_cancel","job_id":running}))["cancellation_requested"],
            true
        );
        assert!(!inventory.is_finished());
        db.execute_batch("COMMIT").unwrap();
        inventory.join().unwrap();
    });
    for id in [running, queued] {
        let job = f.terminal(&id);
        assert_eq!(job["data"]["state"], "cancelled");
        assert!(job["data"]["result"].is_null());
        assert!(job["data"]["error_code"].is_null());
    }
    let rejected = f.terminal(&stale);
    assert_eq!(rejected["data"]["state"], "failed");
    assert_eq!(rejected["data"]["error_code"], "selection_changed");
    assert!(rejected["data"]["progress"]["completed_files"].is_null());
    assert!(rejected["data"]["result"].is_null());
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM storage_content_diagnostics",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
}

#[test]
fn retained_jobs_bound_admission() {
    let f = Fixture::new();
    let page = f.get(json!({"kind":"storage"}));
    for _ in 0..32 {
        assert_eq!(f.terminal(&f.start(&page))["data"]["state"], "completed");
    }
    f.reject(
        json!({"kind":"storage_start","snapshot_id":page["snapshot_id"],
        "tree_id":page["data"]["rows"][0]["id"]}),
        "too_many_jobs",
    );
}

#[test]
fn dropped_owner_does_not_leave_work_for_its_successor() {
    let f = Fixture::new();
    let page = f.get(json!({"kind":"storage"}));
    let tree = &page["data"]["rows"][0];
    let start =
        json!({"kind":"storage_start","snapshot_id":page["snapshot_id"],"tree_id":tree["id"]});
    let db = rusqlite::Connection::open(f.home().join(".codex-usage/storage-diagnostics.sqlite3"))
        .unwrap();
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    let foreign = f.jobs.start(f.home(), "SECRET_A").unwrap();
    let queued = f.start(&page);
    let Fixture {
        root,
        service,
        jobs,
    } = f;
    drop(service);
    let fresh = Fixture {
        root,
        service: Companion::default(),
        jobs,
    };
    fresh.reject(start, "snapshot_expired");
    fresh.reject(
        json!({"kind":"storage_cancel","job_id":queued}),
        "job_unknown",
    );
    fresh.reject(json!({"kind":"storage_job","job_id":queued}), "job_unknown");
    db.execute_batch("COMMIT").unwrap();
    // A queued inventory is a barrier for both earlier operations.
    let after = fresh.get(json!({"kind":"storage"}));
    assert_eq!(after["data"]["rows"][0]["analysis_status"], "not_analyzed");
    assert_eq!(after["data"]["rows"][1]["analysis_status"], "complete");
    assert_eq!(
        fresh
            .jobs
            .status(foreign["operation_id"].as_str().unwrap())
            .unwrap()["state"],
        "completed"
    );
}
