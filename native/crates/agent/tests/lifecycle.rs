mod common;

use common::{Fixture, Local, Recorder, read, until};
use serde_json::json;
use std::{
    fs,
    path::PathBuf,
    process::{Command, Stdio},
    sync::atomic::Ordering,
};

#[test]
fn once_uses_exactly_one_startup_and_reports_failure() {
    for fail in [true, false] {
        let f = Fixture::new();
        let audit = f.settings.with_file_name("audit.json");
        f.backend.fail.store(fail, Ordering::SeqCst);
        f.backend.baseline.store(true, Ordering::SeqCst);
        assert_eq!(
            f.run(&["--capture-once", "--capture-audit", audit.to_str().unwrap()])
                .unwrap(),
            if fail { 2 } else { 0 }
        );
        assert_eq!(
            f.backend.captures(),
            [json!({"request_kind":"startup","preferred_paths":[],"audit_path":audit})]
        );
        assert!(!f.descriptor.exists());
        assert!(f.backend.stopped.load(Ordering::SeqCst));
    }
}

#[test]
fn recovers_interrupted_runs_under_owner_lock() {
    let f = Fixture::new();
    let path = f.descriptor.with_file_name("usage-ledger.sqlite3");
    let db = usage_ledger::open_writer(&path).unwrap();
    db.execute("insert into capture_runs(request_kind, started_at, outcome, ledger_revision, stats_json, error)
        values ('manual','2026-01-01T00:00:00Z','running',0,'{}','')",[]).unwrap();
    drop(db);
    assert_eq!(f.run(&["--capture-once"]).unwrap(), 0);
    let db = usage_ledger::open_reader(&path).unwrap();
    let count:i64=db.query_row("select count(*) from capture_runs where outcome='interrupted' and completed_at is not null",[],|r|r.get(0)).unwrap();
    assert_eq!(count, 1);
}

#[test]
fn startup_failure_releases_lock_and_shutdown_keeps_replaced_descriptor() {
    let f = Fixture::new();
    let busy = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    assert!(
        f.run(&[
            "--port",
            &busy.local_addr().unwrap().port().to_string(),
            "--capture-once"
        ])
        .is_err()
    );
    assert!(!f.descriptor.exists());
    let server = f.launch(&[]);
    let mut replacement = server.descriptor.clone();
    replacement["token"] = json!(format!("other-{}", replacement["token"].as_str().unwrap()));
    fs::write(&f.descriptor, replacement.to_string()).unwrap();
    server.stop();
    assert_eq!(read(&f.descriptor), replacement);
}

#[test]
fn archive_appearance_reconciles_without_waiting_for_interval() {
    let f = Fixture::new();
    let server = f.launch(&[]);
    let mut wire = server.connect();
    until(|| wire.get("/v1/status").1["capture_running"] == false);
    fs::create_dir(f.home.join("archived_sessions")).unwrap();
    until(|| f.backend.captures().len() >= 2);
    assert_eq!(f.backend.captures()[1]["request_kind"], "watcher-recovery");
    server.stop();
}

// Only invoked by this test binary, with a cleared environment and the root
// supplied as cwd. No auxiliary installed executables or service processes.
fn subprocess(mode: &str) {
    let root = std::env::current_dir().unwrap();
    assert!(root.join("config/settings.json").is_file());
    if mode == "parent" {
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).unwrap();
    } else {
        assert_eq!(mode, "background");
        let backend = Recorder::new(root);
        let argv = vec!["agent".into(), "--background".into()];
        let result = usage_agent::run(Local(backend.clone()), argv).unwrap();
        assert_eq!(result, 0);
        assert!(backend.stopped.load(Ordering::SeqCst));
    }
}

fn child(f: &Fixture, mode: &str) -> Command {
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    let root: PathBuf = f.home.parent().unwrap().into();
    cmd.args(["--exact", "transient_stops_on_real_parent_exit"])
        .env_clear()
        .current_dir(&root)
        .env("HOME", &root)
        .env("USERPROFILE", &root)
        .env("CODEX_USAGE_DATA_DIR", f.settings.parent().unwrap())
        .env("CODEX_HOME", root.join("unused-default"))
        .env("USAGE_AGENT_TEST_SUBPROCESS", mode)
        .stdin(Stdio::piped())
        .stdout(Stdio::null());
    #[cfg(windows)]
    for name in ["SystemRoot", "TEMP", "TMP"] {
        if let Some(value) = std::env::var_os(name) {
            cmd.env(name, value);
        }
    }
    cmd
}

#[test]
fn transient_stops_on_real_parent_exit() {
    if let Ok(mode) = std::env::var("USAGE_AGENT_TEST_SUBPROCESS") {
        assert_eq!(std::env::args().nth(1).as_deref(), Some("--exact"));
        return subprocess(&mode);
    }
    let f = Fixture::new();
    let mut parent = child(&f, "parent").spawn().unwrap();
    let mut server = f.launch(&["--parent-pid", &parent.id().to_string()]);
    drop(parent.stdin.take());
    assert!(parent.wait().unwrap().success());
    server.join();
    assert!(!f.descriptor.exists());
}

#[cfg(unix)]
#[test]
fn background_handles_sigterm_and_releases_cross_process_lock() {
    let f = Fixture::new();
    let mut agent = child(&f, "background").spawn().unwrap();
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        until(|| f.descriptor.exists() || agent.try_wait().unwrap().is_some());
        let d = read(&f.descriptor);
        assert_eq!(d["pid"], agent.id());
        assert_eq!(d["process_owner"], "background");
        assert_eq!(f.run(&["--capture-once"]).unwrap(), 2);
        // SAFETY: only the disposable, unreaped test subprocess is signaled.
        assert_eq!(unsafe { libc::kill(agent.id() as i32, libc::SIGTERM) }, 0);
        until(|| agent.try_wait().unwrap().is_some());
    }));
    if agent.try_wait().unwrap().is_none() {
        let _ = agent.kill();
    }
    let status = agent.wait().unwrap();
    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic)
    }
    assert!(status.success());
    assert!(!f.descriptor.exists());
    assert_eq!(f.run(&["--capture-once"]).unwrap(), 0);
}
