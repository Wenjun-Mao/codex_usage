//! Optional differential suite; no Python invocation in the Rust runtime or
//! regular tests. Run: cargo test -p usage-ledger --test parity -- --ignored
use anyhow::{Result, ensure};
use rusqlite::{Connection, types::ValueRef};
use serde_json::{Value, json};
use std::{path::Path, process::Command};
use usage_ledger::{
    advance, create_snapshot, ensure_allowance_tracking, open_writer, revision, verify_snapshot,
};

fn python(mode: &str, path: Option<&Path>) -> Result<Vec<u8>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let binary = std::env::var_os("USAGE_LEDGER_TEST_PYTHON")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            root.join(if cfg!(windows) {
                ".venv/Scripts/python.exe"
            } else {
                ".venv/bin/python"
            })
        });
    let mut command = Command::new(binary);
    command
        .args(["-B", "-I", "tests/oracle.py", mode])
        .env_remove("CODEX_HOME");
    if let Some(path) = path {
        command.arg(path);
    }
    let output = command.output()?;
    ensure!(
        output.status.success(),
        "oracle failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(output.stdout)
}

fn rows(db: &Connection, sql: &str) -> Result<Vec<Vec<Value>>> {
    let mut stmt = db.prepare(sql)?;
    let n = stmt.column_count();
    let mut cursor = stmt.query([])?;
    let mut rows = vec![];
    while let Some(row) = cursor.next()? {
        let mut cols = vec![];
        for i in 0..n {
            cols.push(match row.get_ref(i)? {
                ValueRef::Null => Value::Null,
                ValueRef::Integer(i) => json!(i),
                ValueRef::Real(f) => json!(f),
                ValueRef::Text(bytes) => json!(std::str::from_utf8(bytes)?),
                ValueRef::Blob(_) => anyhow::bail!("unexpected fresh blob"),
            });
        }
        rows.push(cols);
    }
    Ok(rows)
}

#[test]
#[ignore = "test-only Python oracle"]
fn python_process_observes_refresh_and_sqlite_writer_locks() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("lock.db");
    let mut db = open_writer(&path)?;
    let lock = usage_ledger::try_lock_refresh(&path)?;
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let blocked =
        || -> Result<Value> { Ok(serde_json::from_slice(&python("contend", Some(&path))?)?) };
    assert_eq!(blocked()?, json!(["refresh", "writer"]));
    tx.rollback()?;
    assert_eq!(blocked()?, json!(["refresh"]));
    drop(lock);
    assert_eq!(blocked()?, json!([]));
    Ok(())
}

#[test]
#[ignore = "test-only Python oracle"]
fn deterministic_freeze_and_every_fresh_object_and_row() -> Result<()> {
    let frozen = python("freeze", None)?;
    ensure!(
        frozen == include_bytes!("../src/schema7.json"),
        "regenerate schema7.json from tests/oracle.py"
    );
    let temp = tempfile::tempdir()?;
    let mut db = open_writer(&temp.path().join("native.db"))?;
    for mode in ["fresh", "tracked"] {
        if mode == "tracked" {
            let tx = db.transaction()?;
            ensure_allowance_tracking(&tx)?;
            tx.commit()?;
        }
        let expected: Value = serde_json::from_slice(&python(mode, None)?)?;
        let schema = rows(
            &db,
            "select type,name,tbl_name,sql from sqlite_schema order by rowid",
        )?;
        let objects = expected[0].as_array().unwrap();
        assert_eq!(objects.len(), schema.len());
        for (row, object) in schema.iter().zip(objects) {
            assert_eq!(&json!(row), object);
        }
        for (name, values) in expected[1].as_object().unwrap() {
            let mut actual = rows(&db, &format!("select * from \"{name}\" order by rowid"))?;
            if name == "dashboard_preparation_state" || name == "allowance_usage_continuity" {
                let epoch = actual[0][0].as_str().unwrap();
                assert_eq!(epoch.len(), 32);
                u128::from_str_radix(epoch, 16)?;
                actual[0][0] = json!("<epoch>");
            }
            assert_eq!(json!(actual), *values, "{name}");
        }
        assert_eq!(rows(&db, "pragma recursive_triggers")?[0][0], expected[2]);
    }
    Ok(())
}

#[test]
#[ignore = "test-only Python oracle and local v2.13.10 tag"]
fn python_and_rust_open_each_others_databases() -> Result<()> {
    for mode in ["previous", "current"] {
        for native_first in [false, true] {
            let temp = tempfile::tempdir()?;
            let path = temp.path().join("cross.db");
            let write = || -> Result<i64> {
                let mut db = open_writer(&path)?;
                let tx = db.transaction()?;
                ensure_allowance_tracking(&tx)?;
                tx.execute("insert into ledger_models(model_key) values ('rust')", [])?;
                let new = advance(&tx)?;
                tx.commit()?;
                Ok(new)
            };
            if native_first {
                assert_eq!(write()?, 1);
            }
            let report: Value = serde_json::from_slice(&python(mode, Some(&path))?)?;
            println!("Python {mode}, native first={native_first}: {report}");
            assert_eq!(report[1], if native_first { 2 } else { 1 });
            if !native_first {
                assert_eq!(write()?, 2);
            }
            let db = open_writer(&path)?;
            assert_eq!(revision(&db)?, 2);
            assert_eq!(
                rows(
                    &db,
                    "select model_key from ledger_models order by model_key"
                )?,
                vec![vec![json!("python")], vec![json!("rust")]]
            );
            assert_eq!(
                rows(&db, "select count(*) from quota_observations")?[0][0],
                1
            );
            assert_eq!(
                rows(&db, "select kind from allowance_window_dirty")?[0][0],
                "quota"
            );
            let dest = temp.path().join("backup/ledger.db");
            let receipt = create_snapshot(&path, &dest)?;
            let verified: Value = serde_json::from_slice(&python("verify", Some(&receipt))?)?;
            assert_eq!(verify_snapshot(&receipt)?, verified);
        }
    }
    Ok(())
}
