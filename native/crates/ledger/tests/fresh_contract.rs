//! The on-disk schema is an upgrade contract. Compare ordered catalog bytes
//! and all seed rows, including empty tables, not the writer's own validation.
use anyhow::Result;
use rusqlite::{Connection, types::ValueRef};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use usage_ledger::{ensure_allowance_tracking, open_writer};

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
fn every_fresh_and_tracked_object_and_row() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut db = open_writer(&temp.path().join("native.db"))?;
    // Ordered rows of sqlite_schema (including automatic indexes) at the
    // 3.1.5 compatibility boundary. Review SQL changes before updating.
    for (tracked, objects, tables, digest) in [
        (
            false,
            255,
            43,
            "3b7fb2ce51f0a505eba0208454a9ec53389948e760693211014db5e5a8320131",
        ),
        (
            true,
            291,
            47,
            "e309b31b4a5989a9ba646231a2d1506e5e04c0e3495a39f83dd98b0a67d03a21",
        ),
    ] {
        if tracked {
            let tx = db.transaction()?;
            ensure_allowance_tracking(&tx)?;
            tx.commit()?;
        }
        let schema = rows(
            &db,
            "select type,name,tbl_name,sql from sqlite_schema order by rowid",
        )?;
        assert_eq!(schema.len(), objects);
        let actual = Sha256::digest(serde_json::to_vec(&schema)?);
        assert_eq!(format!("{actual:x}"), digest);
        let mut expected = json!({
            "schema_meta": [["schema_version","11"],["parser_version","8"],["project_transition_version","2"],
               ["project_transitions_dirty","1"],["storage_metadata_version","2"]],
            "ledger_meta": [["speed_revision","0"],["speed_metric_version","1"],["schema_version","7"],
               ["ledger_revision","0"],["accounting_writer_epoch","1"]],
            "dashboard_preparation_state": [["<epoch>",0,0]]
        });
        if tracked {
            expected["ledger_meta"]
                .as_array_mut()
                .unwrap()
                .push(json!(["allowance_usage_continuity_installed", "1"]));
            expected["allowance_window_tracking"] =
                json!([["acba3a95958a056a31ad563f95b1c7aada21d756d021a1b989d6a5351403dddc"]]);
            expected["allowance_usage_continuity"] = json!([["<epoch>", 0, 0, null, 1, null]]);
        }
        let mut seen = 0;
        for row in schema.iter().filter(|x| x[0] == "table") {
            let name = row[1].as_str().unwrap();
            let mut values = rows(&db, &format!("select * from \"{name}\" order by rowid"))?;
            if matches!(
                name,
                "dashboard_preparation_state" | "allowance_usage_continuity"
            ) {
                let epoch = values[0][0].as_str().unwrap();
                assert_eq!(epoch.len(), 32);
                u128::from_str_radix(epoch, 16)?;
                values[0][0] = json!("<epoch>");
            }
            let seed = expected
                .as_object_mut()
                .unwrap()
                .remove(name)
                .unwrap_or(json!([]));
            assert_eq!(json!(values), seed, "{name}");
            seen += 1;
        }
        assert_eq!(seen, tables);
        assert_eq!(expected, json!({}));
        assert_eq!(rows(&db, "pragma recursive_triggers")?[0][0], 0);
    }
    Ok(())
}

#[test]
fn separate_process_observes_refresh_and_sqlite_writer_locks() -> Result<()> {
    use std::{env, process::Command};
    if let Some(state) = env::var_os("USAGE_TEST_LOCK_STAGE") {
        let path = std::path::Path::new("contention.sqlite3");
        let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        let lock = usage_ledger::try_lock_refresh(path);
        if state == "free" {
            drop(lock?);
        } else {
            assert!(
                lock.err()
                    .unwrap()
                    .to_string()
                    .contains("ledger parser is busy")
            );
        }
        db.busy_timeout(std::time::Duration::ZERO)?;
        let result = db.execute_batch("begin immediate");
        if state == "both" {
            assert_eq!(
                result.unwrap_err().sqlite_error_code(),
                Some(rusqlite::ErrorCode::DatabaseBusy)
            );
        } else {
            result?;
            db.execute_batch("rollback")?;
        }
        println!("observed {state:?}");
        return Ok(());
    }
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("contention.sqlite3");
    let mut db = open_writer(&path)?;
    let lock = usage_ledger::try_lock_refresh(&path)?;
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let check = |stage: &str| -> Result<()> {
        let output = Command::new(env::current_exe()?)
            .current_dir(temp.path())
            .env("USAGE_TEST_LOCK_STAGE", stage)
            .args([
                "--exact",
                "separate_process_observes_refresh_and_sqlite_writer_locks",
                "--nocapture",
            ])
            .output()?;
        assert!(
            output.status.success(),
            "{stage}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8(output.stdout)?.contains(&format!("observed {stage:?}")));
        Ok(())
    };
    check("both")?;
    tx.rollback()?;
    check("refresh")?;
    drop(lock);
    check("free")
}
