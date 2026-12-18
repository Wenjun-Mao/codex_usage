mod common;
use common::*;
use serde_json::{Value, json};
use std::fs;

#[test]
fn pricing_terminal_and_csv() {
    let f = Fixture::new();
    priced(&f);
    let payload = f.json(&["summary", "--range", "all", "--by", "project", "--json"]);
    assert_eq!(payload["pricing_method"], "effective_dated");
    assert_eq!(payload["rows"][0]["label"], "demo");
    let t = &payload["total"];
    assert_eq!(t["usage"]["total_tokens"], 120);
    assert_eq!(t["usage"]["ordinary_input_tokens"], 65);
    assert_eq!(t["cost"]["ordinary_input_usd"], 0.000325);
    assert_eq!(t["cost"]["cache_write_input_usd"], 0.00005);
    assert_eq!(t["cost"]["uncached_input_usd"], 0.000375);
    let csv = f.ok(&["summary", "--range", "all", "--timezone", "UTC", "--csv"]);
    assert!(csv.contains("\r\n2026-04-29,2026-04-29,1,120,100,25,10,65,75,20,5,"));
    let path = f.dir.path().join("nested/summary.csv");
    f.ok(&[
        "summary",
        "--range",
        "all",
        "--timezone",
        "UTC",
        "--csv",
        path.to_str().unwrap(),
    ]);
    assert_eq!(fs::read_to_string(&path).unwrap(), csv);
    let terminal = f.ok(&["summary", "--range", "all", "--timezone", "UTC"]);
    assert!(terminal.contains("Cache Write") && terminal.contains("Cache Read"));
    assert_eq!(
        terminal
            .lines()
            .last()
            .unwrap()
            .split_whitespace()
            .take(6)
            .collect::<Vec<_>>(),
        ["2026-04-29", "120", "100", "25", "10", "20"]
    );
}

#[test]
fn warm_reuse_archive_and_missing() {
    let f = Fixture::new();
    f.seed("first", "/repo/first", 100, false);
    f.seed("second", "/repo/second", 75, true);
    let args = ["summary", "--range", "all", "--by", "project", "--json"];
    let data = f.json(&args);
    assert_eq!(data["total"]["usage"]["total_tokens"], 175);
    assert_eq!(data["files_archived"], 1);
    let path = f.dir.path().join("timing.json");
    let mut warm = args.to_vec();
    warm.extend(["--timing-output", path.to_str().unwrap()]);
    assert_eq!(f.json(&warm)["total"], data["total"]);
    let timing: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(timing["cache"]["files_reused"], 2);
    assert_eq!(
        timing["phases_seconds"]["total_cli"],
        timing["total_seconds"]
    );
    fs::remove_file(f.file("first", false)).unwrap();
    let missing = f.json(&args);
    assert_eq!(missing["files_retained_missing"], 1);
    assert_eq!(missing["total"], data["total"]);
    let mut selected = args.to_vec();
    selected.extend([
        "--project-key",
        "/REPO/Second/",
        "--project-key",
        "/repo/second",
    ]);
    let p = f.json(&selected);
    assert_eq!(p["project_keys"], json!(["/repo/second"]));
    assert_eq!(p["total"]["usage"]["total_tokens"], 75);
    assert!(!f.home.join(".codex-usage/usage-ledger.sqlite3").exists());
}

#[test]
fn threads_index_and_project() {
    let f = Fixture::new();
    f.seed("thread-1", "/repo/first", 100, false);
    f.seed("thread-2", "/repo/second", 75, false);
    write(
        &f.home.join("session_index.jsonl"),
        &[
            json!({"id":"thread-1","thread_name":"Latest","updated_at":"2026-04-29T10:05:00Z"}),
            json!({"id":"thread-1","thread_name":"Older","updated_at":"2026-04-29T10:04:00Z"}),
        ],
    );
    let t = f.json(&["threads", "--json", "--project-key", "/repo/first"]);
    assert_eq!(t["threads"].as_array().unwrap().len(), 1);
    assert_eq!(t["threads"][0]["title"], "Latest");
    assert_eq!(t["threads"][0]["total_tokens"], 100);
    assert!(t["threads"][0].get("estimated_sync_bytes").is_none());
    assert!(
        f.ok(&["threads"])
            .starts_with("thread-1\tLatest\tfirst\t2026-04-29T10:05:00Z")
    );
}

#[test]
fn transitions_and_aliases() {
    let f = Fixture::new();
    moved(&f);
    let disabled = f.json(&[
        "summary",
        "--no-auto-transitions",
        "--range",
        "all",
        "--by",
        "project",
        "--json",
    ]);
    assert_eq!(disabled["rows"][0]["usage"]["total_tokens"], 300);
    assert_eq!(disabled["project_transitions"], json!([]));
    let suggested = f.json(&["transitions", "suggest", "--json"]);
    assert_eq!(suggested["observations_count"], 1);
    assert_eq!(suggested["project_transitions"][0]["target_label"], "moved");
    let filtered = f.json(&[
        "summary",
        "--project-key",
        "Example/Moved.git",
        "--range",
        "all",
        "--json",
    ]);
    assert_eq!(
        filtered["project_transitions"],
        suggested["project_transitions"]
    );
    assert_eq!(filtered["total"]["usage"]["total_tokens"], 200);
    let missing = f.json(&[
        "summary",
        "--project-key",
        "/missing",
        "--range",
        "all",
        "--json",
    ]);
    assert_eq!(missing["rows"], json!([]));
    assert_eq!(missing["project_transitions"], json!([]));
}

#[test]
fn storage_analysis_separates_progress() {
    let f = Fixture::new();
    f.seed("first", "/repo/first", 100, false);
    f.seed("second", "/repo/second", 75, true);
    let snapshot = f.json(&["storage", "snapshot", "--json"]);
    assert_eq!(snapshot["totals"]["physical_file_count"], 2);
    let (code, out, err) = f.run(&[
        "storage",
        "analyze",
        "--tree-id",
        "first",
        "--json",
        "--progress-json",
    ]);
    assert_eq!(code, 0, "{err}");
    let data: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(data["analysis"]["files_total"], 1);
    assert_eq!(data["task_tree"]["analysis_status"], "partial");
    use std::io::Write;
    fs::OpenOptions::new()
        .append(true)
        .open(f.file("first", false))
        .unwrap()
        .write_all(b"\n")
        .unwrap();
    let complete = f.json(&["storage", "analyze", "--tree-id", "first", "--json"]);
    assert_eq!(complete["task_tree"]["analysis_status"], "complete");
    assert!(!err.is_empty());
    for line in err.lines() {
        assert!(serde_json::from_str::<Value>(line).unwrap().is_object());
    }
    let terminal = f.ok(&["storage", "snapshot", "--project-key", "/repo/first"]);
    assert!(terminal.contains("Task trees:"));
    assert!(!terminal.contains(" | second |"));
    assert!(!f.home.join(".codex-usage/cli").exists());
}

#[test]
fn report_and_settings() {
    let f = Fixture::new();
    priced(&f);
    let path = f.dir.path().join("report.html");
    let settings = f.dir.path().join("settings.json");
    fs::write(
        &settings,
        json!({"schema_version":1,"theme":"night","timezone":"Asia/Tokyo"}).to_string(),
    )
    .unwrap();
    let config = settings.to_str().unwrap();
    let p = f.json(&[
        "summary",
        "--range",
        "all",
        "--json",
        "--by",
        "hour",
        "--settings",
        config,
    ]);
    assert_eq!(p["rows"][0]["key"], "2026-04-29 19:00");
    f.ok(&[
        "report",
        "--settings",
        config,
        "--range",
        "all",
        "--output",
        path.to_str().unwrap(),
    ]);
    let html = fs::read_to_string(path).unwrap();
    assert!(html.contains("Codex Usage"));
    assert!(html.contains("data-codex-theme=\"night\""));
    assert!(html.contains("demo"));
    assert!(html.contains("Task Storage"));
    assert!(!html.contains("href=\"command:"));
    f.ok(&[
        "report",
        "--settings",
        config,
        "--theme",
        "day",
        "--range",
        "all",
        "--project-key",
        "/missing",
    ]);
    let empty = fs::read_to_string(f.home.join("output/report.html")).unwrap();
    assert!(empty.contains("data-codex-theme=\"day\""));
    assert!(!empty.contains(">demo<"));
    assert!(empty.contains("Projects: /missing"));
}

#[cfg(target_os = "macos")]
#[path = "checks/export_ui.rs"]
mod export_ui;
#[path = "checks/report.rs"]
mod report;
#[path = "checks/safety.rs"]
mod safety;
