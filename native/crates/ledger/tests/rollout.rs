use anyhow::Result;
use rusqlite::{Connection, functions::FunctionFlags};
use std::{
    fs,
    path::{Path, PathBuf},
};
use usage_ledger::{
    CollectorLock, ROLLOUT_RECEIPT, advance, open_reader, open_writer, revision, verify_snapshot,
};

#[path = "rollout/interrupted.rs"]
mod interrupted;

fn ledger(root: &Path) -> Result<PathBuf> {
    let dir = root.join(".codex-usage");
    fs::create_dir(&dir)?;
    Ok(dir.join("usage-ledger.sqlite3"))
}

fn owner(path: &Path) -> Result<CollectorLock> {
    Ok(CollectorLock::try_acquire(path.parent().unwrap())?.unwrap())
}

fn backups(path: &Path) -> Result<Vec<PathBuf>> {
    let mut found = vec![];
    for entry in path.parent().unwrap().read_dir()? {
        let path = entry?.path().join("snapshot.json");
        if path.is_file() {
            found.push(path);
        }
    }
    Ok(found)
}

fn old(path: &Path) -> Result<Connection> {
    let db = Connection::open(path)?;
    db.create_scalar_function(
        "codex_usage_writer_epoch",
        0,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |_| Ok(1),
    )?;
    Ok(db)
}

fn blocked(db: &Connection, sql: &str) {
    let err = db.execute(sql, []).unwrap_err().to_string();
    assert!(
        err.contains("no such function: codex_usage_native_v3"),
        "{sql}: {err}"
    );
}

#[test]
fn fresh_and_existing_profiles_block_prepared_and_reopened_legacy_writers() -> Result<()> {
    for existing in [false, true] {
        let root = tempfile::tempdir()?;
        let path = ledger(root.path())?;
        let old_handle = if existing {
            drop(open_writer(&path)?);
            let db = old(&path)?;
            db.prepare_cached("delete from files where 0")?
                .execute([])?;
            Some(db)
        } else {
            None
        };
        let lock = owner(&path)?;
        let (db, parser) = lock.startup_managed()?;
        assert!(usage_ledger::try_lock_refresh(&path).is_err());
        assert!(lock.startup_managed().is_err());
        if let Some(handle) = &old_handle {
            assert!(
                handle
                    .prepare_cached("delete from files where 0")?
                    .execute([])
                    .is_err()
            );
            blocked(handle, "update ledger_meta set value='stale'");
        }
        db.execute("insert into ledger_models values (1,'native')", [])?;
        drop((db, parser));
        let mut writer = open_writer(&path)?;
        let tx = writer.transaction()?;
        assert_eq!(advance(&tx)?, 1);
        tx.commit()?;
        drop((writer, lock, old_handle));
        assert!(open_writer(&path).is_err());
        assert!(owner(&path)?.startup().is_err());
        let seal = fs::read(path.with_file_name(ROLLOUT_RECEIPT))?;
        let saved = backups(&path)?;
        assert_eq!(saved.len(), usize::from(existing));
        if existing {
            assert_eq!(verify_snapshot(&saved[0])?["ledger_revision"], 0);
        }
        let legacy = old(&path)?;
        blocked(&legacy, "insert into ledger_models values (2,'old')");
        blocked(
            &legacy,
            "update capture_runs set outcome='failed' where outcome='running'",
        );
        drop(legacy);
        let lock = owner(&path)?;
        drop(lock.startup_managed()?);
        let db = open_writer(&path)?;
        assert_eq!(revision(&db)?, 1);
        db.execute("insert into ledger_models values (2,'restart')", [])?;
        drop((db, lock));
        assert_eq!(backups(&path)?, saved);
        assert_eq!(fs::read(path.with_file_name(ROLLOUT_RECEIPT))?, seal);
        blocked(&old(&path)?, "delete from ledger_models");
        let count: i64 =
            open_reader(&path)?
                .query_row("select count(*) from ledger_models", [], |r| r.get(0))?;
        assert_eq!(count, 2);
    }
    Ok(())
}

#[test]
fn every_non_report_table_refuses_all_legacy_dml_even_without_rows() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let path = ledger(temp.path())?;
    let lock = owner(&path)?;
    let (native, _refresh) = lock.startup_managed()?;
    let old = old(&path)?;
    let tables = old
        .prepare("select distinct tbl_name from sqlite_schema where name glob 'codex_writer_*'")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut total = 0;
    for name in tables {
        if matches!(
            name.as_str(),
            "rendered_reports"
                | "allowance_event_costs"
                | "allowance_report_cache"
                | "speed_html_cache"
                | "speed_report_cache"
        ) {
            continue;
        }
        let col: String = old.query_row(&format!("pragma table_info({name})"), [], |r| r.get(1))?;
        for sql in [
            format!("insert into {name} select * from {name} where 0"),
            format!("update {name} set {col}={col} where 0"),
            format!("delete from {name} where 0"),
        ] {
            blocked(&old, &sql);
            assert_eq!(native.execute(&sql, [])?, 0);
            total += 1;
        }
    }
    assert_eq!(total, 108);
    old.create_scalar_function(
        "codex_usage_native_v3",
        0,
        FunctionFlags::SQLITE_UTF8,
        |_| Ok(0),
    )?;
    assert!(
        old.execute("delete from ledger_meta", [])
            .unwrap_err()
            .to_string()
            .contains("native Codex Usage collector required")
    );
    Ok(())
}

#[test]
fn missing_changed_or_wrong_state_never_rebacks_up_the_current_ledger() -> Result<()> {
    for damage in [
        "no seal",
        "corrupt seal",
        "no manifest",
        "changed manifest",
        "no backup",
        "same-size corruption",
        "unsealed backup",
        "no metadata",
        "wrong metadata",
        "no guard",
        "wrong guard",
        "no ledger",
        "replaced ledger",
    ] {
        let temp = tempfile::tempdir()?;
        let path = ledger(temp.path())?;
        drop(open_writer(&path)?);
        let state = path.with_file_name(ROLLOUT_RECEIPT);
        let lock = owner(&path)?;
        let (db, refresh) = lock.startup_managed()?;
        db.execute("insert into ledger_models values (1,'new')", [])?;
        match damage {
            "no metadata" => db.execute_batch("delete from ledger_meta where key='native_v3_adopted'")?,
            "wrong metadata" => db.execute_batch("update ledger_meta set value='{}' where key='native_v3_adopted'")?,
            "no guard" => db.execute_batch("drop trigger usage_native_v3_capture_runs_update")?,
            "wrong guard" => db.execute_batch("drop trigger usage_native_v3_files_delete;
                create trigger usage_native_v3_files_delete before delete on files begin select 1; end")?,
            _ => {}
        }
        drop((db, refresh, lock));
        let receipt = backups(&path)?.pop().unwrap();
        let backup = receipt.with_file_name("ledger.sqlite3");
        match damage {
            "no seal" => fs::remove_file(&state)?,
            "corrupt seal" => fs::write(&state, b"{}")?,
            "no manifest" => fs::remove_file(&receipt)?,
            "changed manifest" => {
                let mut contents = fs::read(&receipt)?;
                contents.push(b' ');
                fs::write(&receipt, contents)?;
            }
            "no backup" => fs::remove_file(&backup)?,
            "same-size corruption" => {
                let mut bytes = fs::read(&backup)?;
                *bytes.last_mut().unwrap() ^= 1;
                fs::write(&backup, bytes)?;
            }
            "unsealed backup" => fs::write(backup.with_file_name("ledger.sqlite3-wal"), b"other")?,
            "no ledger" => fs::remove_file(&path)?,
            "replaced ledger" => {
                fs::rename(&path, path.with_file_name("retained.db"))?;
                fs::copy(&backup, &path)?;
            }
            _ => {}
        }
        let saved = backups(&path)?;
        let before = fs::read(&path).ok();
        assert!(owner(&path)?.startup_managed().is_err(), "{damage}");
        assert!(open_writer(&path).is_err(), "{damage}");
        assert_eq!(fs::read(&path).ok(), before, "{damage}");
        assert_eq!(backups(&path)?, saved, "{damage}");
    }
    Ok(())
}

#[test]
fn backup_includes_committed_wal_and_excludes_later_native_changes() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let path = ledger(temp.path())?;
    drop(open_writer(&path)?);
    let legacy = old(&path)?;
    legacy.execute_batch(
        "pragma wal_autocheckpoint=0;
        begin immediate; insert into ledger_models values (1,'in-wal');
        update ledger_meta set value='42' where key='ledger_revision'; commit",
    )?;
    assert!(
        path.with_file_name("usage-ledger.sqlite3-wal")
            .metadata()?
            .len()
            > 0
    );
    let lock = owner(&path)?;
    let (db, _refresh) = lock.startup_managed()?;
    db.execute("insert into ledger_models values (2,'after-adoption')", [])?;
    let receipt = backups(&path)?.pop().unwrap();
    assert_eq!(verify_snapshot(&receipt)?["ledger_revision"], 42);
    let original = open_reader(&receipt.with_file_name("ledger.sqlite3"))?;
    let names: String = original.query_row(
        "select group_concat(model_key) from ledger_models",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(names, "in-wal");
    blocked(&legacy, "delete from ledger_models");
    Ok(())
}

#[test]
fn failed_verification_preserves_the_unadopted_database_and_partial_copy() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let path = ledger(temp.path())?;
    open_writer(&path)?.execute_batch(
        "pragma foreign_keys=off;
        insert into quota_provenance values ('missing','fixture','live')",
    )?;
    let before = fs::read(&path)?;
    let lock = owner(&path)?;
    assert!(
        lock.startup_managed()
            .err()
            .unwrap()
            .to_string()
            .contains("foreign-key")
    );
    assert_eq!(fs::read(&path)?, before);
    assert!(!path.with_file_name(ROLLOUT_RECEIPT).exists());
    assert!(backups(&path)?.is_empty());
    let partial = path
        .parent()
        .unwrap()
        .read_dir()?
        .map(|e| e.unwrap().path().join("ledger.sqlite3"))
        .find(|p| p.is_file())
        .unwrap();
    let bytes = fs::read(&partial)?;
    // Only a test fixture repair. A retry must not overwrite the failed copy.
    old(&path)?.execute("delete from quota_provenance", [])?;
    drop(lock.startup_managed()?);
    assert_eq!(backups(&path)?.len(), 1);
    assert_eq!(fs::read(partial)?, bytes);
    Ok(())
}

#[test]
fn surviving_handles_lose_authority_on_owner_drop() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let path = ledger(temp.path())?;
    let lock = owner(&path)?;
    let (startup, parser) = lock.startup_managed()?;
    drop(parser);
    let request = open_writer(&path)?;
    request.execute("insert into ledger_models values (1,'retained')", [])?;
    drop(lock);
    for db in [startup, request] {
        assert!(
            db.execute("delete from ledger_models", [])
                .unwrap_err()
                .to_string()
                .contains("native Codex Usage collector required")
        );
    }
    let lock = owner(&path)?;
    let (db, _refresh) = lock.startup_managed()?;
    assert_eq!(db.execute("delete from ledger_models", [])?, 1);
    Ok(())
}

#[test]
fn pending_must_still_be_at_the_adoption_revision() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let path = ledger(temp.path())?;
    let lock = owner(&path)?;
    let (mut db, refresh) = lock.startup_managed()?;
    let tx = db.transaction()?;
    advance(&tx)?;
    tx.execute_batch(
        "update ledger_meta set key='native_v3_pending' where key='native_v3_adopted'",
    )?;
    tx.commit()?;
    drop((db, refresh, lock));
    assert!(owner(&path)?.startup_managed().is_err());
    assert_eq!(revision(&open_reader(&path)?)?, 1);
    Ok(())
}

#[test]
fn pending_adoption_finishes_on_either_side_of_receipt_publication() -> Result<()> {
    for published in [false, true] {
        let temp = tempfile::tempdir()?;
        let path = ledger(temp.path())?;
        drop(open_writer(&path)?);
        let lock = owner(&path)?;
        let (db, refresh) = lock.startup_managed()?;
        // Reproduce the committed phase boundary with an authorized fixture writer.
        db.execute_batch(
            "update ledger_meta set key='native_v3_pending' where key='native_v3_adopted'",
        )?;
        drop((db, refresh, lock));
        let state = path.with_file_name(ROLLOUT_RECEIPT);
        let saved = backups(&path)?;
        let receipt = fs::read(&state)?;
        let candidate = path.with_file_name(format!(".adoption-{}.tmp", uuid::Uuid::new_v4()));
        if !published {
            // A stop before exclusive rename leaves only the private candidate.
            fs::rename(&state, &candidate)?;
        }
        blocked(&old(&path)?, "delete from ledger_meta");
        let lock = owner(&path)?;
        let (db, _parser) = lock.startup_managed()?;
        assert!(
            db.prepare("select 1 from ledger_meta where key='native_v3_adopted'")?
                .exists([])?
        );
        assert_eq!(backups(&path)?, saved);
        assert_eq!(fs::read(&state)?, receipt);
        if !published {
            assert_eq!(fs::read(&candidate)?, receipt);
        }
    }
    Ok(())
}
