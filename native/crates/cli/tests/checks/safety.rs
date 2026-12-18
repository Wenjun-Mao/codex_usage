use super::*;
use std::{ffi::OsString, io::Write};

#[test]
fn help_errors_and_explicit_home() {
    let call = |a: &[&str]| invoke(a.iter().map(OsString::from).collect(), None);
    let (code, out, err) = call(&["codex-usage", "summary", "--help"]);
    assert_eq!(code, 0);
    assert!(out.contains("--codex-home") && out.contains("--project-key"));
    assert!(!out.contains("--timing-output"));
    assert!(err.is_empty());
    for cmd in ["storage", "transitions", "summary", "sync"] {
        let (code, out, err) = call(&["codex-usage", cmd]);
        assert_eq!(code, 2);
        assert!(out.is_empty() && !err.is_empty());
    }
    let f = Fixture::new();
    let (code, _, err) = call(&[
        "codex-usage",
        "summary",
        "--codex-home",
        f.home.to_str().unwrap(),
    ]);
    assert_eq!(code, 2);
    assert!(err.contains("CODEX_USAGE_NATIVE_SANDBOX"));
    assert!(!f.home.join(".codex-usage").exists());
}

#[test]
fn temp_spelling_keeps_one_output_identity() {
    let f = Fixture::new();
    priced(&f);
    let raw = f.dir.path().join("sidecar");
    let canonical = usage_profile::canonical(f.dir.path())
        .unwrap()
        .join("sidecar");
    let args = [
        "summary",
        "--csv",
        raw.to_str().unwrap(),
        "--timing-output",
        canonical.to_str().unwrap(),
    ];
    assert_eq!(f.run(&args).0, 2);
    assert!(!raw.exists());
    f.ok(&args[..3]);
    assert!(canonical.is_file());
}

#[test]
fn marker_and_containment() {
    let f = Fixture::new();
    let other = Fixture::new();
    let argv = vec![
        "codex-usage".into(),
        "summary".into(),
        "--codex-home".into(),
        other.home.as_os_str().to_owned(),
    ];
    assert_eq!(invoke(argv, Some(f.dir.path())).0, 2);
    let outside = other.dir.path().join("new/report.html");
    assert_eq!(
        f.run(&["report", "--output", outside.to_str().unwrap()]).0,
        2
    );
    assert!(!outside.parent().unwrap().exists());
    for flag in ["--settings", "--timing-output", "--parallel-audit", "--csv"] {
        assert_eq!(f.run(&["summary", flag, outside.to_str().unwrap()]).0, 2);
    }
    let inside = f.dir.path().join("sidecar");
    let same = inside.to_str().unwrap();
    assert_eq!(
        f.run(&["summary", "--csv", same, "--timing-output", same])
            .0,
        2
    );
    assert!(!inside.exists());
    let marker = f.dir.path().join(".codex-usage-sandbox");
    fs::write(&marker, b"wrong").unwrap();
    assert_eq!(f.run(&["summary"]).0, 2);
    fs::remove_file(marker).unwrap();
    assert_eq!(f.run(&["summary"]).0, 2);
    assert!(!f.home.join(".codex-usage").exists());
    assert!(!other.home.join(".codex-usage").exists());
}

#[cfg(unix)]
#[test]
fn no_aliases() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let f = Fixture::new();
    let other = Fixture::new();
    let link = f.home.join("alias");
    symlink(&other.home, &link).unwrap();
    let output = link.join("nested/output.csv");
    assert_eq!(f.run(&["summary", "--csv", output.to_str().unwrap()]).0, 2);
    assert!(!other.home.join("nested").exists());
    let marker = f.dir.path().join(".codex-usage-sandbox");
    fs::set_permissions(&marker, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(f.run(&["summary"]).0, 2);
    fs::set_permissions(&marker, fs::Permissions::from_mode(0o600)).unwrap();
    other.seed("foreign", "/repo/foreign", 100, false);
    let source = f.file("linked", false);
    fs::hard_link(other.file("foreign", false), &source).unwrap();
    assert_eq!(f.run(&["summary"]).0, 2);
    fs::remove_file(source).unwrap();
    symlink(
        other.home.join("sessions"),
        f.home.join("archived_sessions"),
    )
    .unwrap();
    assert_eq!(f.run(&["storage", "snapshot"]).0, 2);
    assert!(!f.home.join(".codex-usage").exists());
}

#[test]
fn settings_cannot_redirect_and_exports_escape_labels() {
    let f = Fixture::new();
    let other = Fixture::new();
    f.seed("first", "/repo/<script>", 100, false);
    let settings = f.dir.path().join("settings.json");
    fs::write(
        &settings,
        json!({"schema_version":1,"codex_home":other.home,"theme":"night"}).to_string(),
    )
    .unwrap();
    let config = settings.to_str().unwrap();
    let args = [
        "codex-usage",
        "report",
        "--range",
        "all",
        "--settings",
        config,
        "--project-key",
        "/repo/<script>",
        "--codex-home",
        f.home.to_str().unwrap(),
    ];
    let (code, _, err) = invoke(
        args.into_iter().map(OsString::from).collect(),
        Some(f.dir.path()),
    );
    assert_eq!(code, 0, "{err}");
    let html = fs::read_to_string(f.home.join("output/report.html")).unwrap();
    assert!(html.contains("Projects: /repo/&lt;script&gt;"));
    assert!(!html.contains("<script>"));
    assert!(!other.home.join(".codex-usage").exists());
    fs::write(&settings, b"{}").unwrap();
    assert_eq!(f.run(&["threads", "--settings", config]).0, 2);
}

#[test]
fn no_clobber_and_sidecars() {
    let f = Fixture::new();
    priced(&f);
    let path = f.dir.path().join("present");
    let p = path.to_str().unwrap();
    fs::write(&path, b"keep").unwrap();
    assert_eq!(f.run(&["report", "--output", p]).0, 2);
    assert_eq!(f.run(&["summary", "--csv", p]).0, 2);
    assert_eq!(f.run(&["summary", "--parallel-audit", p]).0, 2);
    let managed = f.home.join("sessions/export.jsonl");
    assert_eq!(f.run(&["summary", "--csv", managed.to_str().unwrap()]).0, 2);
    assert!(!managed.exists());
    assert!(!f.home.join(".codex-usage").exists());
    let audit = f.dir.path().join("audit.json");
    let (code, out, err) = f.run(&[
        "summary",
        "--timing-output",
        p,
        "--json",
        "--parallel-audit",
        audit.to_str().unwrap(),
    ]);
    assert_eq!(code, 0);
    assert!(serde_json::from_str::<Value>(&out).is_ok());
    assert!(err.contains("timing sidecar unavailable"));
    assert_eq!(fs::read(&path).unwrap(), b"keep");
    let sidecar: Value = serde_json::from_slice(&fs::read(audit).unwrap()).unwrap();
    assert_eq!(sidecar["usage_run"]["worker_pids"], json!([]));
}

#[test]
fn custom_dst_endpoints_and_rejections() {
    let f = Fixture::new();
    write(
        &f.file("dst", false),
        &[
            json!({"type":"session_meta","timestamp":"2026-03-08T04:00:00Z","payload":{"id":"dst","cwd":"/repo/dst"}}),
            turn("t1", "gpt-5.5"),
            token("2026-03-08T04:59:59Z", 1),
            token("2026-03-08T05:00:00Z", 21),
            token("2026-03-09T03:59:59.999999Z", 61),
            token("2026-03-09T04:00:00Z", 71),
        ],
    );
    for argv in [
        &["summary", "--range", "custom"][..],
        &["summary", "--range", "7d", "--end-date", "2026-03-08"],
        &["summary", "--timezone", "Not/AZone"],
        &["report", "--theme", "midnight"],
        &[
            "summary",
            "--range",
            "custom",
            "--start-date",
            "2026-02-29",
            "--end-date",
            "2026-03-08",
        ],
    ] {
        assert_eq!(f.run(argv).0, 2);
    }
    assert!(!f.home.join(".codex-usage").exists());
    let result = f.json(&[
        "summary",
        "--json",
        "--timezone",
        "America/Toronto",
        "--range",
        "custom",
        "--start-date",
        "2026-03-08",
        "--end-date",
        "2026-03-08",
        "--by",
        "hour",
    ]);
    assert_eq!(result["total"]["usage"]["total_tokens"], 60);
    assert_eq!(result["rows"][0]["key"], "2026-03-08 00:00");
    assert_eq!(result["rows"][1]["key"], "2026-03-08 23:00");
}

#[test]
fn synchronous_summary_drains_multiple_ingest_quanta() {
    let f = Fixture::new();
    f.seed("large", "/repo/large", 100, false);
    let mut file = fs::OpenOptions::new()
        .append(true)
        .open(f.file("large", false))
        .unwrap();
    let row = json!({"type":"compacted","payload":{"body":"a".repeat(65536)}}).to_string();
    for _ in 0..260 {
        write!(file, "\n{row}").unwrap();
    }
    writeln!(file, "\n{}", token("2026-04-29T10:05:00Z", 350)).unwrap();
    drop(file);
    let (code, out, err) = f.run(&["summary", "--range", "all", "--json"]);
    assert_eq!(code, 0, "{err}");
    assert!(err.is_empty(), "{err}");
    assert_eq!(
        serde_json::from_str::<Value>(&out).unwrap()["total"]["usage"]["total_tokens"],
        350
    );
}
