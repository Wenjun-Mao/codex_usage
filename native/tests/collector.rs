mod common;
#[path = "../crates/ingest/tests/common/archive.rs"]
mod compressed;
#[path = "scenarios/contention.rs"]
mod contention;
#[path = "scenarios/image_resume.rs"]
mod image_resume;
#[path = "scenarios/sound.rs"]
mod sound;
use anyhow::Result;
use common::{ID, Profile};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::{Value, json};
use std::{fs, io::Write};

const TIME: &str = "2026-12-17T18:01:10Z";
const REPORT: &str = "/v1/report?range=all&allowance_history=deferred";

fn header(base: Option<usize>) -> Value {
    let reference =
        base.map(|n| json!({"thread_id":ID,"end_ordinal_exclusive":2,"end_byte_offset":n}));
    json!({"type":"session_meta","ordinal":if base.is_some(){2}else{0},"timestamp":TIME,
        "payload":{"id":ID,"history_mode":"paginated","history_base":reference,"cwd":"D:\\Projects\\Demo"}})
}
fn token(ord: i64, n: i64) -> Value {
    json!({"type":"event_msg","timestamp":TIME,"ordinal":ord,
        "payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":n,"output_tokens":0,"total_tokens":n}}}})
}
fn turn(ord: i64, model: &str) -> Value {
    json!({"type":"turn_context","timestamp":TIME,"ordinal":ord,"payload":{"turn_id":"test","model":model}})
}
fn action(v: &Value) -> String {
    format!(
        "{REPORT}&allowance_action={}",
        utf8_percent_encode(&v.to_string(), NON_ALPHANUMERIC)
    )
}

#[test]
fn running_collector_repairs_only_the_gap_then_serves_it_after_restart() -> Result<()> {
    let p = Profile::new()?;
    let opening = format!("{}\n{}\n", header(None), token(1, 100));
    let exact = |ord, total, last| {
        let mut v = token(ord, total);
        v["payload"]["info"]["last_token_usage"] =
            token(ord, last)["payload"]["info"]["total_token_usage"].clone();
        v
    };
    fs::write(p.file(false), &opening)?;
    let packed = compressed::archive(&p.file(false));
    fs::write(
        p.file(true),
        format!(
            "{}\n{}\n{}\n{}\n",
            header(Some(opening.len())),
            turn(3, "gpt-6.3-astra"),
            exact(4, 120, 20),
            exact(5, 150, 30)
        ),
    )?;
    let server = p.start()?;
    assert_eq!(p.total()?, 30);
    let report = server.get(REPORT)?;
    let issued = action(&report["allowance_navigation"]["actions"][0]);
    assert!(
        report["html"]
            .as_str()
            .unwrap()
            .contains("Missing opening history")
    );
    let csv_before = server.get("/v1/agent-activity?range=all")?;
    let started = std::time::Instant::now();
    loop {
        let capture = server.post("/v1/capture", json!({}))?;
        assert_eq!(capture["outcome"], "success");
        if capture["stats"]["archive_recovery"] != "pending" {
            assert_eq!(
                capture["stats"]["archive_recovery"]["added"], 1,
                "{capture}"
            );
            assert_eq!(capture["status"]["coverage"]["history_gap_sources"], 0);
            break;
        }
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(p.total()?, 50);
    assert_eq!(server.request(&issued, None)?.0, 409);
    let repaired = server.get(REPORT)?;
    assert!(
        !repaired["html"]
            .as_str()
            .unwrap()
            .contains("Missing opening history")
    );
    let csv = server.get("/v1/agent-activity?range=all")?;
    assert_ne!(csv, csv_before);
    server.stop()?;
    let restarted = p.start()?;
    assert_eq!(restarted.get("/v1/agent-activity?range=all")?, csv);
    assert_eq!(p.total()?, 50);
    assert!(packed.is_file() && !p.file(false).exists());
    restarted.stop()?;
    Ok(())
}

#[test]
fn real_agent_recovers_a_replaced_continuation_then_restarts() -> Result<()> {
    let p = Profile::new()?;
    let opening = format!("{}\n{}\n", header(None), token(1, 100));
    let continuation = format!(
        "{}\n{}\n{}\n{}\n",
        header(Some(opening.len())),
        turn(3, "gpt-6.3-astra"),
        token(4, 120),
        token(5, 150)
    );
    let page = p.file(true);
    fs::write(&page, &continuation)?;
    let server = p.start()?;
    assert_eq!(p.total()?, 30);
    let health = server.get("/v1/health")?;
    assert_eq!(health["ok"], true);
    assert_eq!(health["status"]["coverage"]["history_gap_sources"], 1);
    let report = server.get(REPORT)?;
    let html = report["html"].as_str().unwrap();
    assert!(html.contains("Missing opening history") && html.contains("gpt-6.3-astra"));
    assert_eq!(report["report_scope"], health["status"]["report_scope"]);
    let issued = action(&report["allowance_navigation"]["actions"][0]);
    assert_ne!(
        server.get(&issued)?["allowance_navigation"]["deferred"],
        true
    );
    let tmp = page.with_extension("new");
    fs::write(
        &tmp,
        format!(
            "{continuation}{}\n{}\n",
            turn(6, "gpt-6.2-sol"),
            token(7, 180)
        ),
    )?;
    fs::rename(tmp, &page)?;
    let capture = server.post("/v1/capture", json!({}))?;
    assert_eq!(capture["outcome"], "success");
    assert_eq!(capture["status"]["coverage"]["history_gap_sources"], 1);
    assert_eq!(p.total()?, 60);
    let (status, stale) = server.request(&issued, None)?;
    assert_eq!(
        (status, &stale["code"]),
        (409, &json!("allowance_scope_expired"))
    );
    let project = server.get("/v1/projects")?;
    assert_eq!(project["projects"].as_array().unwrap().len(), 1);
    assert_eq!(server.get("/v1/tasks")?["tasks"][0]["task_id"], ID);
    assert_eq!(server.get("/v1/transitions")?["transitions"], json!([]));
    let child = server.get("/v1/companion/health")?;
    assert_eq!(
        child["data"]["ledger_revision"],
        capture["status"]["ledger_revision"]
    );
    assert!(!child.to_string().contains(p.root.to_str().unwrap()));
    fs::write(p.file(false), opening)?;
    let compact = server.post("/v1/companion/query", json!({"kind":"capture"}))?;
    assert_eq!(
        compact["data"]["status"]["coverage"]["history_gap_sources"],
        0
    );
    assert_eq!(compact["data"]["outcome"], "success");
    assert!(
        compact["data"]["status"]
            .get("last_capture_error")
            .is_none()
    );
    assert_eq!(p.total()?, 180);
    let csv = server.get("/v1/agent-activity?range=all")?;
    assert_eq!(csv["row_count"], 1);
    assert!(csv["csv"].as_str().unwrap().contains(",180,"));
    let report = server.get(REPORT)?;
    let html = report["html"].as_str().unwrap();
    assert!(!html.contains("Missing opening history"));
    assert!(html.contains("gpt-6.3-astra") && html.contains("gpt-6.2-sol"));
    assert_eq!(
        server.post("/v1/capture", json!({}))?["stats"]["source_bytes_read"],
        0
    );
    assert_eq!(p.total()?, 180);
    server.stop()?;
    assert!(!p.descriptor.exists());
    let server = p.start()?;
    assert_eq!(server.get("/v1/agent-activity?range=all")?, csv);
    assert_eq!(p.total()?, 180);
    server.get("/v1/allowance/diagnostics")?;
    server.get("/v1/storage/snapshot")?;
    let mut file = fs::OpenOptions::new().append(true).open(page)?;
    writeln!(file, "{}", token(8, 200))?;
    drop(file);
    server.post("/v1/capture", json!({}))?;
    assert_eq!(p.total()?, 200);
    server.stop()?;
    let db = usage_ledger::open_reader(&p.db)?;
    assert_eq!(
        db.query_row("pragma integrity_check", [], |r| r.get::<_, String>(0))?,
        "ok"
    );
    assert_eq!(
        db.query_row("select count(*) from pragma_foreign_key_check", [], |r| r
            .get::<_, i64>(
            0
        ))?,
        0
    );
    Ok(())
}

#[test]
fn guard_rejects_unrelated_homes_and_audits_only_owned_profiles() -> Result<()> {
    let p = Profile::new()?;
    let bad = p
        .command()
        .env_remove("CODEX_USAGE_NATIVE_SANDBOX")
        .arg("--capture-once")
        .output()?;
    assert!(!bad.status.success());
    assert!(!p.db.exists());
    let bad = p
        .command()
        .env("CODEX_CLI_PATH", p.root.parent().unwrap().join("other"))
        .arg("--capture-once")
        .output()?;
    assert!(!bad.status.success());
    assert!(!p.db.exists());
    let audit = p.root.join("settings/audit.json");
    assert!(
        p.command()
            .args(["--capture-once", "--capture-audit"])
            .arg(&audit)
            .status()?
            .success()
    );
    let value: Value = serde_json::from_slice(&fs::read(audit)?)?;
    assert_eq!(value["engine"], "native-rust");
    assert_eq!(value["capture_run_id"], 1);
    assert!(!p.descriptor.exists());
    Ok(())
}

#[test]
fn bad_local_time_zone_allows_safe_recovery_through_the_client() -> Result<()> {
    let p = Profile::new()?;
    let server = p.start()?;
    server.post("/v1/settings", json!({"timezone":"Invalid/Zone"}))?;
    {
        let health = server.get("/v1/health")?;
        assert_eq!(health["ok"], true);
        assert!(health["status"]["capabilities"].as_array().is_some());
        assert!(health["status"].get("report_scope").is_none());
        assert_eq!(server.request(REPORT, None)?.0, 400);
    }
    server.stop()?;
    let server = p.start()?;
    assert!(server.get("/v1/status")?.get("report_scope").is_none());
    server.post("/v1/settings", json!({"timezone":"America/Toronto"}))?;
    let report = server.get(REPORT)?;
    assert!(!report["report_scope"].is_null());
    assert_eq!(
        server.get("/v1/status")?["report_scope"],
        report["report_scope"]
    );
    server.stop()
}

#[path = "../crates/legacy/tests/common/mod.rs"]
mod legacy;

#[test]
fn divergent_cache_requires_a_valid_choice_before_writing() -> Result<()> {
    let p = Profile::new()?;
    let editor = if cfg!(target_os = "macos") {
        "Library/Application Support"
    } else if cfg!(windows) {
        "AppData/Roaming"
    } else {
        ".config"
    };
    let a = p.home.join(".codex-usage-cache/usage-cache-v9.sqlite3");
    let b = p.root.join(editor).join(
        "Code/User/globalStorage/wenjun-mao.codex-usage-dashboard/cache/usage-cache-v9.sqlite3",
    );
    legacy::make(&a, "task", &[100])?;
    legacy::make(&b, "task", &[150])?;
    let server = p.start()?;
    let plan = server.get("/v1/migration/plan")?;
    assert_eq!(plan["requires_precedence"], true);
    for bad in [json!({}), json!({"task":"not-a-cache"})] {
        let (status, reply) =
            server.request("/v1/migration/run", Some(json!({"precedence":bad})))?;
        assert_eq!(status, 400);
        assert!(reply["error"].as_str().unwrap().contains("precedence"));
        assert!(!reply.to_string().contains(p.root.to_str().unwrap()));
        assert_eq!(p.total()?, 0);
    }
    // Precedence takes the exact issued string, including Windows separators.
    let selected = plan["conflicts"][0]["sources"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .find(|source| std::path::Path::new(source) == a)
        .unwrap();
    let choice = json!({"precedence":{"task":selected}});
    assert_eq!(
        server.post("/v1/migration/run", choice.clone())?["ledger_changed"],
        true
    );
    assert_eq!(p.total()?, 100);
    assert_eq!(
        server.post("/v1/migration/run", choice)?["ledger_changed"],
        false
    );
    assert_eq!(p.total()?, 100);
    assert_eq!(server.request("/v1/jobs/unknown", None)?.0, 400);
    assert_eq!(
        server
            .request("/v1/jobs/unknown/cancel", Some(json!({})))?
            .0,
        400
    );
    server.stop()
}

#[test]
fn support_evidence_is_bounded_and_belongs_to_a_completed_history() -> Result<()> {
    let p = Profile::new()?;
    let page = p.file(false);
    let mut reading = token(2, 100);
    reading["payload"]["rate_limits"] = json!({"plan_type":"pro",
        "primary":{"used_percent":12,"window_minutes":10080,"resets_at":1798135200}});
    fs::write(
        &page,
        format!(
            "{}\n{}\n{reading}\n",
            header(None),
            turn(1, "gpt-6.3-astra")
        ),
    )?;
    let server = p.start()?;
    let diagnostics = || -> Result<Value> {
        let response = server.get("/v1/allowance/diagnostics")?;
        let text = response["text"].as_str().unwrap();
        assert!(text.len() <= 48 * 1024 && !text.contains(ID) && !text.contains("Demo"));
        Ok(serde_json::from_str(text)?)
    };
    let view = server.get(REPORT)?;
    assert_eq!(diagnostics()?["evidence"]["state"], "not_generated");
    let issued = action(&view["allowance_navigation"]["actions"][0]);
    server.get(&issued)?;
    let first = diagnostics()?;
    assert_eq!(first["evidence"]["state"], "cached");
    assert_eq!(first["evidence"]["capture_count"], 1);
    assert_eq!(first["ledger_revision"], view["ledger_revision"]);
    server.get(REPORT)?;
    assert_eq!(first["evidence"], diagnostics()?["evidence"]);
    writeln!(
        fs::OpenOptions::new().append(true).open(page)?,
        "{}",
        token(3, 120)
    )?;
    server.post("/v1/capture", json!({}))?;
    assert_eq!(p.total()?, 120);
    assert_eq!(diagnostics()?["evidence"]["state"], "not_generated");
    Ok(())
}
