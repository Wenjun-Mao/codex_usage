mod common;
use common::{Fixture, until};
use serde_json::json;
use std::{fs, io::Write, sync::atomic::Ordering, thread, time::Duration};

#[test]
fn idle_health_matches_status_and_prevents_a_second_owner_until_shutdown() {
    let f = Fixture::new();
    let server = f.launch(&["--parent-pid", &std::process::id().to_string()]);
    let mut client = server.connect();
    until(|| {
        let (code, status) = client.get("/v1/status");
        code == 200
            && status["capture_running"] == false
            && status["storage_maintenance"]["pending"] == false
            && status["storage_maintenance"]["last_result"]["outcome"] == "absent"
    });
    let (code, status) = client.get("/v1/status");
    assert_eq!(code, 200);
    assert_eq!(status["ledger_revision"], 22);
    assert_eq!(status["agent_pid"], std::process::id());
    assert_eq!(status["codex_home"], f.home.to_str().unwrap());
    assert_eq!(status["api_version"], 1);
    assert_eq!(status["dirty_paths"], 0);
    assert_eq!(status["capabilities"], json!(["custom-report-range"]));
    assert!(status["next_capture_seconds"].is_null());
    let maintenance = &status["storage_maintenance"];
    assert_eq!(maintenance["running"], false);
    assert_eq!(
        maintenance["runtime"],
        json!({"version":"3.54.1","source_id":usage_ledger::SQLITE_SOURCE_ID})
    );
    let result = &maintenance["last_result"];
    assert_eq!(result["mode"], "PASSIVE");
    assert!(result["seconds"].as_f64().unwrap() >= 0.0);
    assert_eq!(
        chrono::DateTime::parse_from_rfc3339(result["completed_at"].as_str().unwrap())
            .unwrap()
            .offset()
            .local_minus_utc(),
        0
    );
    let (code, health) = client.get("/v1/health");
    assert_eq!(code, 200);
    assert_eq!(health["status"], status);
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(f.home.join(".codex-usage/agent.lock"))
        .unwrap();
    let denied = fs2::FileExt::try_lock_exclusive(&lock).unwrap_err();
    assert_eq!(
        denied.raw_os_error(),
        fs2::lock_contended_error().raw_os_error()
    );
    server.stop();
    fs2::FileExt::try_lock_exclusive(&lock).unwrap();
}

#[test]
fn transient_descriptor_health_dirty_and_coalescing() {
    let f = Fixture::new();
    *f.backend.blocked.lock().unwrap() = true;
    let launch = "a".repeat(48);
    let server = f.launch(&[
        "--parent-pid",
        &std::process::id().to_string(),
        "--launch-id",
        &launch,
    ]);
    let d = &server.descriptor;
    assert_eq!(d["launch_id"], launch);
    assert_eq!(d["parent_pid"], std::process::id());
    assert_eq!(d["process_owner"], "transient");
    assert_eq!(d["codex_home"], f.home.to_str().unwrap());
    assert!(d["token"].as_str().unwrap().len() >= 32);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        for (name, mode) in [("", 0o700), ("agent.lock", 0o600), ("agent.json", 0o600)] {
            assert_eq!(
                f.descriptor
                    .parent()
                    .unwrap()
                    .join(name)
                    .metadata()
                    .unwrap()
                    .mode()
                    & 0o777,
                mode
            );
        }
    }
    until(|| !f.backend.captures().is_empty());
    let mut wire = server.connect();
    let (code, health) = wire.get("/v1/health");
    assert_eq!(code, 200);
    assert_eq!(health["capabilities"], json!(["custom-report-range"]));
    assert_eq!(health["status"]["capture_running"], true);
    assert_eq!(health["status"]["api_version"], 1);
    assert!(health["status"]["next_capture_seconds"].is_null());
    assert!(!health.to_string().contains(d["token"].as_str().unwrap()));
    let mut manual = server.connect();
    let join = thread::spawn(move || {
        manual.post(
            "/v1/capture",
            json!({"request_kind":"pretend","audit_path":"forged"}),
        )
    });
    let file = f.home.join("sessions").join("TASK.JSONL");
    fs::write(&file, "{}\n").unwrap();
    until(|| wire.get("/v1/status").1["dirty_paths"] == 1);
    f.backend.release();
    assert_eq!(
        join.join().unwrap(),
        (200, json!({"outcome":"success","request_kind":"startup"}))
    );
    assert_eq!(f.backend.captures().len(), 1);
    let (status, body) = wire.post(
        "/v1/capture",
        json!({"request_kind":"spoof","audit_path":"forged"}),
    );
    assert_eq!(status, 200);
    assert_eq!(body["request_kind"], "manual");
    assert_eq!(
        f.backend.captures()[1],
        json!({"request_kind":"manual","preferred_paths":[file]})
    );
    assert_eq!(wire.get("/v1/status").1["capture_running"], false);
    server.stop();
    assert!(!f.descriptor.exists());
}

#[test]
fn shutdown_interrupts_keepalive_partial_headers_and_unfinished_body() {
    let f = Fixture::new();
    let server = f.launch(&[]);
    let mut header = server.connect();
    let mut body = server.connect();
    let mut idle = server.connect();
    header
        .io
        .get_mut()
        .write_all(b"GET /v1/status HTTP/1.1\r\nHost:")
        .unwrap();
    let partial = format!(
        "POST /v1/capture HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {}\r\nContent-Length: 2\r\n\r\n{{",
        body.token
    );
    body.io.get_mut().write_all(partial.as_bytes()).unwrap();
    until(|| idle.get("/v1/status").1["capture_running"] == false);
    thread::sleep(Duration::from_millis(40));
    let start = std::time::Instant::now();
    server.stop();
    assert!(start.elapsed() < Duration::from_secs(2));
    assert!(!f.descriptor.exists());
    assert_eq!(f.backend.captures().len(), 1);
}

#[test]
fn api_routes_preserve_query_status_codes_and_private_errors() {
    let f = Fixture::new();
    let server = f.launch(&[]);
    let mut wire = server.connect();
    assert_eq!(
        wire.get("/v1/report?project_key=A+B&project_key=%E5%8C%97&range=&project_key=")
            .1["query"],
        json!({"project_key":["A B","\u{5317}",""],"range":[""]})
    );
    for key in ["allowance_scope_expired", "breakdown_scope_expired"] {
        assert_eq!(
            wire.get(&format!("/v1/report?stale={key}")),
            (409, json!({"code":key,"error":"expired"}))
        );
    }
    assert_eq!(
        wire.get("/v1/report?bad"),
        (400, json!({"error":"unissued"}))
    );
    assert_eq!(wire.get("/v1/unknown").0, 404);
    assert_eq!(wire.get("/v1/jobs/id/other").0, 400);
    assert_eq!(wire.post("/v1/jobs/id/cancel", json!({})).0, 200);
    assert_eq!(wire.post("/v1/storage/jobs", json!({"tree_id":"t"})).0, 202);
    assert_eq!(
        wire.post("/v1/storage/jobs", json!({"tree_id":"  "})).0,
        400
    );
    assert_eq!(
        wire.post("/v1/migration/run", json!({"precedence":{"a":false}}))
            .0,
        400
    );
    assert_eq!(
        wire.post("/v1/companion/query", json!({})),
        (
            400,
            json!({"schema_version":1,"error_code":"selection_expired"})
        )
    );
    assert_eq!(
        wire.post("/v1/companion/query", json!({"kind":"private"})),
        (500, json!({"schema_version":1,"error_code":"query_failed"}))
    );
    assert_eq!(wire.get("/v1/service").1["supported"], false);
    server.stop();
}

#[test]
fn rejects_unauthorized_and_ambiguous_requests_before_dispatch() {
    let f = Fixture::new();
    let server = f.launch(&[]);
    let auth = format!(
        "Authorization: Bearer {}\r\n",
        server.descriptor["token"].as_str().unwrap()
    );
    for (host, authorization, extra, code) in [
        ("127.0.0.1", "", "", 401),
        ("localhost", "Authorization: Bearer x\r\n", "", 401),
        ("localhost", &auth, "Origin: null\r\n", 403),
        ("127.0.0.1:80@example.org", &auth, "", 400),
        ("example.org", &auth, "", 400),
        ("localhost", &auth, "Host: localhost\r\n", 400),
        ("localhost", &auth, &auth, 400),
        ("localhost", &auth, "Content-Length: 2097153\r\n", 400),
        (
            "localhost",
            &auth,
            "Content-Length: 0\r\nContent-Length: 0\r\n",
            400,
        ),
        ("localhost", &auth, "Transfer-Encoding: chunked\r\n", 400),
        ("localhost", &auth, "Content-Length: -1\r\n", 400),
    ] {
        let request =
            format!("POST /v1/shutdown HTTP/1.1\r\nHost: {host}\r\n{authorization}{extra}\r\n");
        assert_eq!(server.connect().raw(&request).0, code);
    }
    for body in ["not-json", "42", "null", "[]"] {
        assert_eq!(
            server.connect().request("POST", "/v1/shutdown", body).0,
            400
        );
    }
    assert_eq!(server.connect().get("/v1/status").0, 200);
    server.stop();
}

#[test]
fn pipelined_post_is_not_replayed_and_disconnect_is_not_a_retry() {
    let f = Fixture::new();
    let server = f.launch(&[]);
    let mut wire = server.connect();
    until(|| wire.get("/v1/status").1["capture_running"] == false);
    let head = format!(
        " HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {}\r\n",
        wire.token
    );
    let post = format!("POST /v1/capture{head}Content-Length: 2\r\n\r\n{{}}");
    let request = format!("{post}GET /v1/status{head}\r\n");
    assert_eq!(wire.raw(&request).0, 200);
    assert_eq!(wire.response().1["ledger_revision"], 22);
    assert_eq!(f.backend.captures().len(), 2);
    let mut lost = server.connect();
    lost.io.get_mut().write_all(post.as_bytes()).unwrap();
    drop(lost);
    until(|| f.backend.captures().len() >= 3);
    thread::sleep(Duration::from_millis(80));
    server.stop();
    assert_eq!(f.backend.captures().len(), 3)
}

#[test]
fn baseline_is_explicit_and_failure_resets_retry_delay() {
    let f = Fixture::new();
    f.backend.baseline.store(true, Ordering::SeqCst);
    let server = f.launch(&[]);
    let mut wire = server.connect();
    until(|| {
        f.backend.captures().len() == 2 && wire.get("/v1/status").1["capture_running"] == false
    });
    assert_eq!(f.backend.captures()[1]["request_kind"], "baseline");
    assert_eq!(
        wire.post("/v1/settings", json!({"capture_interval_minutes":15}))
            .0,
        200
    );
    f.backend.fail.store(true, Ordering::SeqCst);
    assert_eq!(wire.post("/v1/capture", json!({})).0, 500);
    let mut delay = || {
        wire.get("/v1/status").1["next_capture_seconds"]
            .as_f64()
            .unwrap()
    };
    assert!((55.0..=60.0).contains(&delay()));
    f.backend.fail.store(false, Ordering::SeqCst);
    assert_eq!(wire.post("/v1/capture", json!({})).0, 200);
    assert!(
        wire.get("/v1/status").1["next_capture_seconds"]
            .as_f64()
            .unwrap()
            > 895.0
    );
    server.stop();
}
