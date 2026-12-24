//! Optional differential check: the exact release source, never the working
//! Python tree. All settings, ledger files and inputs belong to this test.
use anyhow::{Result, ensure};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use usage_ledger::{CollectorLock, advance, open_writer, revision};

const RELEASE: &str = "4562d4c8ac5e938be2ea3f571a41bb52250164cb";

#[test]
#[ignore = "requires the local v2.14.0 source object and test Python"]
fn released_collector_is_fenced_but_snapshot_dashboard_still_renders() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let python = std::env::var_os("USAGE_LEDGER_TEST_PYTHON")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            root.join(if cfg!(windows) {
                ".venv/Scripts/python.exe"
            } else {
                ".venv/bin/python"
            })
        });
    let workspace = tempfile::tempdir()?;
    let dir = workspace.path();
    let archive = Command::new("git")
        .current_dir(&root)
        .args(["archive", "--format=zip", RELEASE, "src/codex_usage"])
        .output()?;
    ensure!(archive.status.success(), "local v2.14.0 source unavailable");
    fs::write(dir.join("release.zip"), archive.stdout)?;
    let run = |step: &str| -> Result<()> {
        let output = Command::new(&python)
            .args(["-IB", "tests/released_rollout.py", step])
            .arg(dir)
            .env("HOME", dir)
            .env("USERPROFILE", dir)
            .env("CODEX_HOME", dir.join("home"))
            .env("CODEX_USAGE_DATA_DIR", dir.join("config"))
            .env("PATH", dir)
            .output()?;
        ensure!(
            output.status.success(),
            "v2.14.0 {step}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(())
    };
    run("seed")?;
    let state = dir.join("home/.codex-usage");
    let path = state.join("usage-ledger.sqlite3");
    for step in ["adopt", "restart"] {
        {
            let owner = CollectorLock::try_acquire(&state)?.unwrap();
            drop(owner.startup_managed()?);
            let mut db = open_writer(&path)?;
            if step == "adopt" {
                let tx = db.transaction()?;
                tx.execute(
                    "insert into ledger_models(model_key) values ('native-only')",
                    [],
                )?;
                usage_ledger::audio::install(&tx)?;
                ensure!(
                    tx.execute(
                        "insert into ledger_audio_events
                         select generation_id,printf('%064x',1),printf('%064x',2),
                                printf('%064x',3),timestamp_us,project_id,'generate',
                                'succeeded',100,0,80,1
                         from ledger_usage_events join ledger_contexts using(context_id)",
                        [],
                    )? == 1,
                    "missing synthetic audio row"
                );
                tx.execute(
                    "insert into ledger_meta values ('audio_coverage_v1','{\"status\":\"complete\"}')",
                    [],
                )?;
                advance(&tx)?;
                tx.commit()?;
            }
            assert!(revision(&db)? > 0);
            assert!(usage_ledger::audio::available(&db)?);
        }
        run(step)?;
    }
    Ok(())
}
