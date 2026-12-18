mod common;
use anyhow::Result;
use common::{Fixture, Local};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};
use usage_agent::{Backend, Request};
use usage_ledger::{CollectorLock, ROLLOUT_RECEIPT, open_reader, open_writer};

struct Production(Local, PathBuf, AtomicBool);

struct ChangeAfterRead(Local, PathBuf);

impl Backend for ChangeAfterRead {
    fn managed_rollout(&self) -> bool {
        true
    }

    fn admit(&self, home: &Path, path: &Path) -> Result<()> {
        self.0.admit(home, path)?;
        // Model another settings publisher after CLI load but before startup.
        fs::write(
            path,
            serde_json::json!({"schema_version":1,"codex_home":self.1}).to_string(),
        )?;
        Ok(())
    }

    fn handle(&self, _req: Request) -> Result<Value> {
        anyhow::bail!("unexpected capture")
    }
}

#[test]
fn managed_startup_rechecks_selection_after_admission_with_or_without_editor() -> Result<()> {
    for editor in [false, true] {
        for background in [false, true] {
            let f = Fixture::new();
            let replacement = f.home.with_file_name("other");
            fs::create_dir_all(replacement.join("sessions"))?;
            let mut args = vec!["--capture-once"];
            if background {
                args.push("--background");
            }
            if editor {
                args.extend(["--expected-codex-home", f.home.to_str().unwrap()]);
            }
            let error = common::run_control(
                ChangeAfterRead(Local(f.backend.clone()), replacement.clone()),
                f.args(&args),
            )
            .unwrap_err();
            assert!(error.to_string().contains("CODEX_HOME changed"), "{error}");
            assert_eq!(
                common::read(&f.settings)["codex_home"],
                serde_json::json!(replacement)
            );
            assert!(!f.descriptor.exists());
            assert!(!f.descriptor.with_file_name(ROLLOUT_RECEIPT).exists());
            assert!(!f.descriptor.with_file_name("usage-ledger.sqlite3").exists());
            assert!(!replacement.join(".codex-usage").exists());
        }
    }
    Ok(())
}

#[test]
fn active_previous_owner_blocks_a_guarded_home_switch() -> Result<()> {
    let f = Fixture::new();
    let previous = f.home.with_file_name("previous");
    let state = previous.join(".codex-usage");
    fs::create_dir_all(&state)?;
    let mut saved = common::read(&f.settings);
    saved["codex_home"] = serde_json::json!(previous);
    fs::write(&f.settings, saved.to_string())?;
    let setup = || {
        common::run_control(
            Production(
                Local(f.backend.clone()),
                f.descriptor.parent().unwrap().into(),
                AtomicBool::new(false),
            ),
            f.args(&[
                "--expected-codex-home",
                previous.to_str().unwrap(),
                "--set-codex-home",
                f.home.to_str().unwrap(),
            ]),
        )
    };
    let owner = CollectorLock::try_acquire(&state)?.unwrap();
    assert!(setup().unwrap_err().to_string().contains("still running"));
    assert_eq!(common::read(&f.settings), saved);
    drop(owner);
    assert_eq!(setup()?, 0);
    assert_eq!(
        common::read(&f.settings)["codex_home"],
        serde_json::json!(f.home)
    );
    assert!(!state.join("usage-ledger.sqlite3").exists());
    assert!(!f.descriptor.parent().unwrap().exists());
    Ok(())
}

#[test]
fn managed_settings_lock_blocks_startup_setup_and_retirement() -> Result<()> {
    let f = Fixture::new();
    let before = fs::read(&f.settings)?;
    let lock = fs::File::create(f.settings.with_file_name(".settings.json.selection.lock"))?;
    fs2::FileExt::try_lock_exclusive(&lock)?;
    let home = f.home.to_str().unwrap();
    for args in [
        vec!["--capture-once"],
        vec!["--background", "--capture-once"],
        vec!["--set-codex-home", home],
        vec!["--expected-codex-home", home, "--uninstall-service"],
    ] {
        let error = common::run_control(
            Production(
                Local(f.backend.clone()),
                f.descriptor.parent().unwrap().into(),
                AtomicBool::new(false),
            ),
            f.args(&args),
        )
        .unwrap_err();
        assert!(error.to_string().contains("settings are busy"), "{error}");
        assert_eq!(fs::read(&f.settings)?, before);
        assert!(!f.descriptor.with_file_name(ROLLOUT_RECEIPT).exists());
    }
    Ok(())
}

impl Backend for Production {
    fn managed_rollout(&self) -> bool {
        if self.2.load(Ordering::SeqCst) {
            assert!(CollectorLock::try_acquire(&self.1).unwrap().is_none());
            assert!(!self.1.join("agent.json").exists());
        }
        true
    }

    fn admit(&self, home: &Path, path: &Path) -> Result<()> {
        self.0.admit(home, path)?;
        self.2.store(true, Ordering::SeqCst);
        Ok(())
    }

    fn handle(&self, req: Request) -> Result<Value> {
        assert!(self.1.join(ROLLOUT_RECEIPT).is_file());
        let db = open_writer(&self.1.join("usage-ledger.sqlite3"))?;
        db.execute(
            "insert into ledger_models(model_key) values ('startup')",
            [],
        )?;
        self.0.handle(req)
    }
}

fn outcome(path: &Path) -> Result<String> {
    Ok(open_reader(path)?.query_row("select outcome from capture_runs", [], |r| r.get(0))?)
}

#[test]
fn backup_precedes_recovery_and_a_failed_restart_cannot_publish_or_capture() -> Result<()> {
    let fixture = Fixture::new();
    let dir = fixture.descriptor.parent().unwrap();
    let path = dir.join("usage-ledger.sqlite3");
    open_writer(&path)?.execute(
        "insert into capture_runs(request_kind,started_at,outcome,ledger_revision,stats_json,error)
        values ('manual','2026-01-01T00:00:00Z','running',0,'{}','')",
        [],
    )?;
    let run = |args: &[&str]| {
        common::run_control(
            Production(
                Local(fixture.backend.clone()),
                dir.to_owned(),
                AtomicBool::new(false),
            ),
            fixture.args(args),
        )
    };
    let refresh = usage_ledger::try_lock_refresh(&path)?;
    assert!(run(&["--capture-once"]).is_err());
    assert!(fixture.backend.captures().is_empty());
    assert_eq!(outcome(&path)?, "running");
    drop(refresh);
    assert_eq!(run(&["--capture-once"])?, 0);
    assert_eq!(outcome(&path)?, "interrupted");
    let receipt = dir
        .read_dir()?
        .map(|e| e.unwrap().path().join("snapshot.json"))
        .find(|p| p.is_file())
        .unwrap();
    assert_eq!(
        outcome(&receipt.with_file_name("ledger.sqlite3"))?,
        "running"
    );
    assert_eq!(fixture.backend.captures().len(), 1);
    fs::remove_file(dir.join(ROLLOUT_RECEIPT))?;
    assert!(run(&["--capture-once"]).is_err());
    assert_eq!(fixture.backend.captures().len(), 1);
    assert!(!fixture.descriptor.exists());
    assert_eq!(outcome(&path)?, "interrupted");
    assert!(usage_ledger::verify_snapshot(&receipt).is_ok());
    Ok(())
}

#[test]
fn explicit_reset_retires_the_binding_but_preserves_the_original() -> Result<()> {
    let f = Fixture::new();
    let dir = f.descriptor.parent().unwrap();
    let path = dir.join("usage-ledger.sqlite3");
    drop(open_writer(&path)?);
    let run = |args: &[&str]| {
        common::run_control(
            Production(
                Local(f.backend.clone()),
                dir.to_owned(),
                AtomicBool::new(false),
            ),
            f.args(args),
        )
    };
    assert_eq!(run(&["--capture-once"])?, 0);
    let marker = dir.join(ROLLOUT_RECEIPT);
    let original = fs::read(&marker)?;
    let receipt = dir
        .read_dir()?
        .map(|e| e.unwrap().path().join("snapshot.json"))
        .find(|p| p.is_file())
        .unwrap();
    assert_eq!(run(&["--reset-local-data"])?, 0);
    assert!(!marker.exists() && !path.exists());
    assert_eq!(run(&["--capture-once"])?, 0);
    assert_ne!(fs::read(marker)?, original);
    usage_ledger::verify_snapshot(&receipt)?;
    Ok(())
}
