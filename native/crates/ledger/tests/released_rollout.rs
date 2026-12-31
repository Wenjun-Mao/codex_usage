//! Required upgrade gate: the exact release source, never the working
//! Python tree. All settings, ledger files and inputs belong to this test.
use anyhow::{Result, ensure};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use usage_ledger::{CollectorLock, advance, open_writer, revision};

const RELEASE: &str = "4562d4c8ac5e938be2ea3f571a41bb52250164cb";

#[test]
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
    let run = |step: &str| -> Result<Value> {
        let output = Command::new(&python)
            .arg("-IB")
            .arg(root.join("native/qualification/migration/released_subject.py"))
            .arg(step)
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
        Ok(serde_json::from_slice(&output.stdout)?)
    };
    assert_eq!(run("seed")?["outcome"], "success");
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
        let result = run(step)?;
        assert_eq!(result["usage_events"], 1);
        assert_eq!(result["tokens"], 1234);
        assert_eq!(result["runs"], 1);
        assert_eq!(result["native_before"], 0);
        assert_eq!(result["native_after"], 1);
        assert_eq!(result["descriptor"], false);
        assert_eq!(
            result["revision"],
            result["saved_revision"].as_i64().unwrap() + 1
        );
        for op in ["start", "capture", "parser"] {
            assert!(
                result[op]
                    .as_str()
                    .unwrap()
                    .contains("no such function: codex_usage_native_v3"),
                "{step}/{op}"
            );
        }
        let reports = result["reports"].as_array().unwrap();
        assert_eq!(reports.len(), 2);
        for report in reports {
            assert!(report[0].as_str().unwrap().contains("1,234"));
            assert_eq!(report[1], true);
        }
        let snapshot = dir.join(step).join(".codex-usage/usage-ledger.sqlite3");
        let db = rusqlite::Connection::open_with_flags(
            snapshot,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        let count = |sql: &str| db.query_row(sql, [], |row| row.get::<_, i64>(0));
        assert!(count("select count(*) from rendered_reports")? > 0);
        assert_eq!(count("select count(*) from ledger_audio_events")?, 1);
        assert_eq!(count("select count(*) from pragma_foreign_key_check")?, 0);
        assert_eq!(
            count(
                "select count(*) from sqlite_schema where type='trigger' and tbl_name='ledger_audio_events'"
            )?,
            0
        );
        assert_eq!(
            db.query_row("pragma quick_check", [], |r| r.get::<_, String>(0))?,
            "ok"
        );
    }
    Ok(())
}
