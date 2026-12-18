mod common;
use common::{Fixture, read};
use serde_json::json;
use std::{fs, sync::atomic::Ordering};

#[test]
fn detached_reset_needs_admission_and_explicit_removal() {
    let f = Fixture::new();
    let moved = f.home.with_file_name("moved");
    fs::rename(&f.home, &moved).unwrap();
    let original = fs::read(&f.settings).unwrap();
    let reset = ["--reset-local-data", "--remove-settings"];
    assert!(f.run(&["--reset-local-data"]).is_err());
    f.backend.allowed.store(false, Ordering::SeqCst);
    assert!(f.run(&reset).is_err());
    f.backend.allowed.store(true, Ordering::SeqCst);
    fs::write(&f.home, b"not a directory").unwrap();
    assert!(f.run(&reset).is_err());
    fs::remove_file(&f.home).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        symlink(f.home.with_file_name("missing"), &f.home).unwrap();
        assert!(f.run(&reset).is_err());
        fs::remove_file(&f.home).unwrap();
        let alias = f.settings.with_file_name("alias");
        fs::hard_link(&f.settings, &alias).unwrap();
        assert!(f.run(&reset).is_err());
        fs::remove_file(alias).unwrap();
    }
    assert_eq!(fs::read(&f.settings).unwrap(), original);
    assert_eq!(f.run(&reset).unwrap(), 0);
    assert!(!f.home.exists() && !f.settings.exists());
    assert!(moved.join("sessions").is_dir());
}

#[test]
fn admission_precedes_home_access_and_is_rechecked_on_updates() {
    let f = Fixture::new();
    let original = fs::read(&f.settings).unwrap();
    f.backend.allowed.store(false, Ordering::SeqCst);
    for args in [
        vec!["--background"],
        vec!["--set-codex-home", f.home.to_str().unwrap()],
        vec!["--reset-local-data", "--remove-settings"],
        vec!["--service-status"],
        vec!["--uninstall-service"],
    ] {
        assert_eq!(
            f.run(&args).unwrap_err().to_string(),
            "denied test admission"
        );
    }
    assert_eq!(fs::read(&f.settings).unwrap(), original);
    assert!(!f.descriptor.parent().unwrap().exists());
    f.backend.allowed.store(true, Ordering::SeqCst);
    let server = f.launch(&[]);
    f.backend.allowed.store(false, Ordering::SeqCst);
    let mut wire = server.connect();
    assert_eq!(wire.post("/v1/settings", json!({"theme":"night"})).0, 500);
    assert_eq!(wire.get("/v1/settings").1["theme"], "auto");
    assert_eq!(fs::read(&f.settings).unwrap(), original);
    server.stop();
}

#[test]
fn refuses_to_overwrite_newer_home_selection() {
    let f = Fixture::new();
    let server = f.launch(&[]);
    let mut replacement = read(&f.settings);
    replacement["codex_home"] = json!(f.home.with_file_name("newer"));
    fs::write(&f.settings, replacement.to_string()).unwrap();
    let response = server
        .connect()
        .post("/v1/settings", json!({"theme":"night"}));
    assert_eq!(response.0, 409);
    assert_eq!(response.1["code"], "settings_changed");
    assert_eq!(read(&f.settings), replacement);
    server.stop();
}

#[test]
fn controls_fail_closed_and_never_install() {
    let f = Fixture::new();
    for args in [
        vec!["--install-service"],
        vec!["--remove-settings"],
        vec!["--reset-local-data", "--capture-once"],
        vec!["--parent-pid", "0"],
        vec!["--parent-pid", "1", "--launch-id", "AA"],
        vec!["--launch-id", "abc"],
        vec!["--reset-local-data", "--service-status"],
    ] {
        assert_eq!(f.run(&args).unwrap(), 2);
    }
    assert_eq!(f.backend.admissions.load(Ordering::SeqCst), 0);
    assert!(f.run(&["--uninstall-service"]).is_err());
    assert_eq!(f.run(&["--service-status"]).unwrap(), 0);
    assert!(!f.descriptor.parent().unwrap().exists());
}

#[test]
fn settings_preserve_legacy_consent_and_commit_atomically() {
    let f = Fixture::new();
    let server = f.launch(&[]);
    let mut wire = server.connect();
    let before = wire.get("/v1/settings").1;
    assert_eq!(before["onboarding_complete"], true);
    assert_eq!(before["native_onboarding_complete"], false);
    for invalid in [
        json!({"capture_interval_minutes":true}),
        json!({"capture_interval_minutes":0}),
        json!({"capture_interval_minutes":1441}),
        json!({"theme":"blue"}),
        json!({"background_capture":"no"}),
        json!({"codex_home":"other"}),
        json!({"auto_project_transitions":1}),
        json!({"daily_update_checks":null}),
    ] {
        assert_eq!(wire.post("/v1/settings", invalid).0, 400);
        assert_eq!(wire.get("/v1/settings").1, before);
    }
    let (code,updated)=wire.post("/v1/settings",json!({"transfer_folder":"blocked","schema_version":98,
        "capture_interval_minutes":1,"theme":"night","timezone":"  UTC ","auto_project_transitions":false}));
    assert_eq!(code, 200);
    assert_eq!(updated["transfer_folder"], "unused");
    assert_eq!(updated["schema_version"], 1);
    assert_eq!(updated["timezone"], "UTC");
    assert_eq!(updated["native_onboarding_complete"], false);
    assert_eq!(read(&f.settings), updated);
    assert_eq!(wire.get("/v1/report").1["theme"], "night");
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        assert_eq!(fs::metadata(&f.settings).unwrap().mode() & 0o777, 0o600);
    }
    server.stop();
    let restarted = f.launch(&[]);
    assert_eq!(restarted.connect().get("/v1/settings").1, updated);
    restarted.stop();
}

#[test]
fn new_private_settings_and_guarded_reset_preserve_unrelated_files() {
    let f = Fixture::new();
    fs::remove_file(&f.settings).unwrap();
    fs::remove_dir(f.settings.parent().unwrap()).unwrap();
    assert_eq!(
        f.run(&["--set-codex-home", f.home.to_str().unwrap()])
            .unwrap(),
        0
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        assert_eq!(
            fs::metadata(f.settings.parent().unwrap()).unwrap().mode() & 0o777,
            0o700
        );
    }
    let state = f.descriptor.parent().unwrap();
    let server = f.launch(&[]);
    let original = read(&f.descriptor);
    assert_eq!(f.run(&[]).unwrap(), 2);
    assert_eq!(f.run(&["--background"]).unwrap(), 0);
    assert!(f.run(&["--reset-local-data"]).is_err());
    assert_eq!(read(&f.descriptor), original);
    server.stop();
    let ledger = state.join("usage-ledger.sqlite3");
    let session = f.home.join("sessions/data.jsonl");
    fs::write(&session, "{}\n").unwrap();
    fs::write(state.join("note"), "keep").unwrap();
    fs::create_dir(state.join("rebuilds")).unwrap();
    let unknown = state.join("rebuilds/note");
    fs::write(&unknown, "keep").unwrap();
    assert!(f.run(&["--reset-local-data"]).is_err());
    assert!(ledger.is_file());
    fs::remove_file(unknown).unwrap();
    assert_eq!(f.run(&["--reset-local-data"]).unwrap(), 0);
    assert!(f.settings.exists());
    assert!(!ledger.exists());
    assert_eq!(
        f.run(&["--reset-local-data", "--remove-settings"]).unwrap(),
        0
    );
    assert!(!f.settings.exists());
    assert!(session.is_file());
    assert!(state.join("note").is_file());
}

#[cfg(unix)]
#[test]
fn rejects_private_aliases_without_touching_target() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    let target = f.home.join("untouched");
    fs::write(&target, "safe").unwrap();
    let state = f.descriptor.parent().unwrap();
    fs::create_dir(state).unwrap();
    for name in ["agent.lock", "agent.json", "usage-ledger.sqlite3-wal"] {
        let file = state.join(name);
        symlink(&target, &file).unwrap();
        assert!(f.run(&["--capture-once"]).is_err());
        assert!(f.run(&["--reset-local-data"]).is_err());
        fs::remove_file(file).unwrap();
    }
    fs::remove_file(&f.settings).unwrap();
    symlink(&target, &f.settings).unwrap();
    assert!(
        f.run(&["--set-codex-home", f.home.to_str().unwrap()])
            .is_err()
    );
    assert_eq!(fs::read_to_string(target).unwrap(), "safe");
}
