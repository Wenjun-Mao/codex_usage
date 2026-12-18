//! Optional parity run with the repository reference implementation. Runs
//! solely on synthetic data with every ambient profile variable cleared.
mod common;
use anyhow::{Result, ensure};
use common::Fixture;
use rusqlite::Connection;
use serde_json::{Value, json};
#[path = "../../../qualification/reference_process.rs"]
mod reference_process;
use std::path::Path;

fn oracle(f: &Fixture, mode: &str, ledger: &Path) -> Result<Value> {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let result = reference_process::isolated(&f.root, &f.root, None)
        .current_dir(&f.root)
        .env("CODEX_HOME", &f.home)
        .args(["-I", "-B"])
        .arg(here.join("tests/reference.py"))
        .arg(mode)
        .arg(&f.home)
        .arg(&f.editor)
        .arg(&f.cache)
        .arg(ledger)
        .output()?;
    ensure!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    Ok(serde_json::from_slice(&result.stdout)?)
}

fn rows(db: &Connection, query: &str) -> Result<Vec<Vec<rusqlite::types::Value>>> {
    let mut stmt = db.prepare(query)?;
    let count = stmt.column_count();
    Ok(stmt
        .query_map([], |row| (0..count).map(|i| row.get(i)).collect())?
        .collect::<rusqlite::Result<_>>()?)
}

fn parity(mode: &str) -> Result<()> {
    let f = Fixture::new()?;
    let path = f.root.join("reference/usage-ledger.sqlite3");
    let expected = oracle(&f, mode, &path)?;
    if mode != "repair" {
        assert_eq!(f.plan()?, expected["plan"]);
    }
    let choices = if mode == "conflict" {
        assert!(f.run(json!({})).is_err());
        json!({"task-1":f.cache})
    } else {
        json!({})
    };
    assert_eq!(f.run(choices.clone())?, expected["result"], "{mode}");
    if mode != "conflict" {
        assert_eq!(f.run(choices)?, expected["repeated"]);
    }
    let db = usage_ledger::open_reader(&f.ledger)?;
    let reference = usage_ledger::open_reader(&path)?;
    for query in [
        "select * from files",
        "select * from usage_records",
        "select * from session_metadata",
        "select * from parser_checkpoints",
        "select * from ledger_sources",
        "select source_id,generation_key,generation_number,status,captured_size,captured_mtime_ns,head_sha256,boundary_sha256,record_count from ledger_generations",
        "select * from ledger_usage_events",
        "select * from ledger_tasks",
        "select * from ledger_contexts",
        "select * from ledger_projects",
        "select * from ledger_models",
        "select * from image_operations",
        "select * from ledger_image_events",
        "select * from ledger_transitions",
        "select * from storage_files",
        "select source_path,source_digest,outcome,json_extract(detail_json,'$.imported'),json_extract(detail_json,'$.replaced'),json_extract(detail_json,'$.skipped') from migration_audit order by migration_id",
    ] {
        assert_eq!(
            rows(&db, query)?,
            rows(&reference, query)?,
            "{mode}: {query}"
        );
    }
    assert_eq!(expected["totals"], json!([100, 75]));
    assert_eq!(
        f.scalar::<i64>("select sum(total_tokens) from ledger_usage_events")?,
        175
    );
    if mode == "images" {
        assert_eq!(
            f.scalar::<i64>("select output_count from ledger_image_events")?,
            2
        );
    }
    if mode == "legacy" {
        use std::io::Write;
        let raw = f.home.join("sessions/rollout-task-1.jsonl");
        let mut file = std::fs::OpenOptions::new().append(true).open(raw)?;
        let extra = json!({"type":"event_msg","timestamp":"2026-09-12T10:01:01Z",
            "payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":200,"total_tokens":200}}}});
        writeln!(file, "{extra}")?;
        drop(file);
        for _ in 0..4 {
            let report = usage_ingest::capture(&mut f.db()?, &f.home, false)?;
            if report["baseline_pending"] == false {
                break;
            }
        }
        assert_eq!(f.scalar::<i64>("select sum(total_tokens) from ledger_usage_events join ledger_generations using(generation_id) where status='trusted'")?,200);
        let report = usage_ingest::capture(&mut f.db()?, &f.home, false)?;
        assert_eq!(report["file_errors"], 0, "{report}");
        assert_eq!(report["source_bytes_read"], 0, "{report}");
    }
    Ok(())
}

#[test]
#[ignore = "requires repository Python reference environment"]
fn python_cache_union() -> Result<()> {
    parity("prefix")
}
#[test]
#[ignore = "requires repository Python reference environment"]
fn python_precedence() -> Result<()> {
    parity("conflict")
}
#[test]
#[ignore = "requires repository Python reference environment"]
fn python_images() -> Result<()> {
    parity("images")
}
#[test]
#[ignore = "requires repository Python reference environment"]
fn python_interrupted_publication() -> Result<()> {
    parity("repair")
}
#[test]
#[ignore = "requires repository Python reference environment"]
fn legacy_checkpoint_native_repair_then_append() -> Result<()> {
    parity("legacy")
}
