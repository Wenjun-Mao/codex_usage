//! A real, parent-owned collector. No compatibility calls are mocked.
use super::{ID, Profile, REPORT, header, legacy, token, turn};
use crate::common::Server;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::sync::Barrier;
use std::thread;
use std::time::{Duration, Instant};

fn begin(server: &Server) -> Result<String> {
    let (status, job) = server.request("/v1/storage/jobs", Some(json!({"tree_id": ID})))?;
    assert_eq!(status, 202);
    let id = job["operation_id"].as_str().context("operation id")?;
    Ok(format!("/v1/jobs/{id}"))
}

fn until(server: &Server, path: &str, expected: &str) -> Result<Value> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let job = server.get(path)?;
        if job["state"] == expected {
            return Ok(job);
        }
        ensure!(
            job["completed_at"] == "" && Instant::now() < deadline,
            "storage job: expected {expected}, saw {}",
            job["state"]
        );
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn cancelling_storage_does_not_drop_a_capture_or_a_legacy_import() -> Result<()> {
    let p = Profile::new()?;
    let path = p.file(false);
    fs::write(
        &path,
        format!(
            "{}\n{}\n{}\n",
            header(None),
            turn(1, "gpt-6.3-astra"),
            token(2, 101)
        ),
    )?;
    let cache = p.home.join(".codex-usage-cache/usage-cache-v9.sqlite3");
    legacy::make(&cache, "separate-task", &[7])?;
    let server = p.start()?;
    assert_eq!(p.total()?, 101);
    let prior = until(&server, &begin(&server)?, "completed")?;
    assert_eq!(prior["result"]["tree_id"], ID);
    let lock = rusqlite::Connection::open(p.home.join(".codex-usage/storage-diagnostics.sqlite3"))?;
    let previous: i64 = lock.query_row(
        "select analyzed_offset from storage_content_diagnostics where task_id=?",
        [ID],
        |r| r.get(0),
    )?;
    assert_eq!(previous, path.metadata()?.len() as i64);
    writeln!(
        OpenOptions::new().append(true).open(&path)?,
        "{}",
        token(3, 138)
    )?;

    // Queue a second analysis behind a pinned writer. This makes the two
    // cancellation states deterministic even when the source is tiny.
    lock.execute_batch("begin immediate")?;
    let running = begin(&server)?;
    until(&server, &running, "running")?;
    let waiting = begin(&server)?;
    let gate = Barrier::new(5);
    thread::scope(|scope| -> Result<()> {
        let capture = scope.spawn(|| {
            gate.wait();
            server.post("/v1/capture", json!({}))
        });
        let migrate = scope.spawn(|| {
            gate.wait();
            server.post("/v1/migration/run", json!({}))
        });
        let report = scope.spawn(|| {
            gate.wait();
            server.request(REPORT, None)
        });
        let snapshot = scope.spawn(|| {
            gate.wait();
            server.get("/v1/storage/snapshot")
        });
        gate.wait();
        let second = server.post(&format!("{waiting}/cancel"), json!({}))?;
        assert_eq!(second["state"], "cancelled");
        server.post(&format!("{running}/cancel"), json!({}))?;
        lock.execute_batch("commit")?;
        until(&server, &running, "cancelled")?;
        until(&server, &waiting, "cancelled")?;
        capture.join().unwrap()?;
        assert_eq!(migrate.join().unwrap()?["ledger_changed"], true);
        let (status, payload) = report.join().unwrap()?;
        match status {
            200 => assert!(payload["html"].as_str().unwrap().contains("gpt-6.3-astra")),
            409 => {
                // A staged report must be rejected if the ledger advanced
                // before its issued actions could be published.
                assert_eq!(payload["code"], "report_scope_expired");
                assert!(payload.get("html").is_none());
            }
            _ => panic!("unexpected dependent report status {status}"),
        }
        let current = server.get(REPORT)?;
        assert_eq!(
            current["ledger_revision"],
            server.get("/v1/status")?["ledger_revision"]
        );
        assert!(current["html"].as_str().unwrap().contains("gpt-6.3-astra"));
        snapshot.join().unwrap()?;
        Ok(())
    })?;
    assert_eq!(p.total()?, 145);
    let offset: i64 = lock.query_row(
        "select analyzed_offset from storage_content_diagnostics where task_id=?",
        [ID],
        |r| r.get(0),
    )?;
    assert_eq!(offset, previous);
    let result = until(&server, &begin(&server)?, "completed")?;
    assert_eq!(result["result"]["tree_id"], ID);
    let final_size: i64 = lock.query_row(
        "select analyzed_offset from storage_content_diagnostics where task_id=?",
        [ID],
        |r| r.get(0),
    )?;
    assert_eq!(final_size, path.metadata()?.len() as i64);
    drop(lock);
    server.post("/v1/capture", json!({}))?;
    assert_eq!(
        server.post("/v1/migration/run", json!({}))?["ledger_changed"],
        false
    );
    assert_eq!(server.get("/v1/agent-activity?range=all")?["row_count"], 2);
    assert_eq!(p.total()?, 145);
    server.stop()?;
    Ok(())
}
