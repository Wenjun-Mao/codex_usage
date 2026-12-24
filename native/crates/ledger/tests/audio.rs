//! Synthetic schema-7 profiles only. No collector service or user discovery.
use anyhow::Result;
use rusqlite::Connection;
use std::{
    fs,
    path::{Path, PathBuf},
};
use usage_ledger::{CollectorLock, audio, open_reader, open_writer};

const INSERT: &str = "INSERT INTO ledger_audio_events VALUES
    (1,printf('%064x',1),printf('%064x',2),printf('%064x',3),10,1,'generate','succeeded',100,0,80,1)";
const UPDATE: &str = "UPDATE ledger_audio_events SET requested_ms=300";
const DELETE: &str = "DELETE FROM ledger_audio_events";
const REPORT: &str = "INSERT INTO rendered_reports VALUES ('test',0,'test','2026-12-24','ok')";

fn ledger(root: &Path) -> Result<PathBuf> {
    let dir = root.join(".codex-usage");
    fs::create_dir_all(&dir)?;
    Ok(dir.join("usage-ledger.sqlite3"))
}

fn owner(path: &Path) -> Result<CollectorLock> {
    Ok(CollectorLock::try_acquire(path.parent().unwrap())?.unwrap())
}

fn seed(db: &Connection) -> Result<()> {
    let tx = db.unchecked_transaction()?;
    audio::install(&tx)?;
    tx.execute_batch(
        "INSERT INTO ledger_sources VALUES (1,'fixture','','','active','','',0,0,'',NULL,0,0,'','');
         INSERT INTO ledger_generations VALUES (1,1,'first',1,'trusted',0,0,'','',0,'',NULL);
         INSERT INTO ledger_projects VALUES (1,'test','test','[]','');
         INSERT INTO ledger_meta VALUES ('audio_coverage_v1','{\"status\":\"complete\"}');",
    )?;
    tx.execute(INSERT, [])?;
    assert!(audio::available(&tx)?);
    tx.commit()?;
    Ok(())
}

fn count(db: &Connection, sql: &str) -> Result<i64> {
    Ok(db.query_row(sql, [], |r| r.get(0))?)
}

#[test]
fn unmanaged_install_is_transactional_and_rejects_nul_suffixes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = ledger(dir.path())?;
    let db = open_writer(&path)?;
    assert!(!audio::available(&db)?);
    assert!(audio::install(&db).is_err());
    let tx = db.unchecked_transaction()?;
    audio::install(&tx)?;
    assert!(audio::available(&tx)?);
    tx.rollback()?;
    assert!(!audio::available(&db)?);
    seed(&db)?;
    for name in ["call_hash", "owner_hash", "receipt_hash"] {
        let bad = format!("UPDATE ledger_audio_events SET {name}={name}||char(0)||'x'");
        assert!(
            db.execute(&bad, [])
                .unwrap_err()
                .to_string()
                .contains("CHECK")
        );
    }
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM ledger_meta WHERE key GLOB 'native_audio_*'"
        )?,
        0
    );
    drop(db);
    let reopened = open_writer(&path)?;
    assert!(audio::available(&reopened)?);
    assert_eq!(reopened.execute(UPDATE, [])?, 1);
    Ok(())
}

#[test]
fn managed_adoption_and_reopen_bind_exact_rows_through_rollback_and_cascade() -> Result<()> {
    for existing in [false, true] {
        let dir = tempfile::tempdir()?;
        let path = ledger(dir.path())?;
        if existing {
            seed(&open_writer(&path)?)?;
        }
        let lock = owner(&path)?;
        let (db, refresh) = lock.startup_managed()?;
        if !existing {
            assert!(!audio::available(&db)?);
            seed(&db)?;
        }
        assert!(audio::available(&db)?);
        let proof = "SELECT value FROM ledger_meta WHERE key GLOB 'native_audio_event_v1:*'";
        let prior: String = db.query_row(proof, [], |r| r.get(0))?;
        let tx = db.unchecked_transaction()?;
        tx.execute(UPDATE, [])?;
        assert!(audio::available(&tx)?);
        assert_ne!(tx.query_row(proof, [], |r| r.get::<_, String>(0))?, prior);
        tx.rollback()?;
        assert_eq!(db.query_row(proof, [], |r| r.get::<_, String>(0))?, prior);
        drop((refresh, db, lock));
        let lock = owner(&path)?;
        drop(lock.startup_managed()?);
        let writer = open_writer(&path)?;
        writer.execute(
            &format!(
                "{INSERT} ON CONFLICT(generation_id,call_hash) DO UPDATE SET allow_estimate=0"
            ),
            [],
        )?;
        assert!(audio::available(&writer)?);
        writer.execute("DELETE FROM ledger_generations", [])?;
        assert_eq!(
            count(&writer, "SELECT count(*) FROM ledger_audio_events")?,
            0
        );
        assert!(audio::available(&writer)?);
    }
    Ok(())
}

#[test]
fn expired_collector_and_detached_report_writer_cannot_change_audio() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = ledger(dir.path())?;
    let lock = owner(&path)?;
    let (db, refresh) = lock.startup_managed()?;
    seed(&db)?;
    drop(refresh);
    let writer = open_writer(&path)?;
    drop(lock);
    for stale in [db, writer] {
        assert!(stale.execute(UPDATE, []).is_err());
        assert!(stale.execute(DELETE, []).is_err());
        assert!(audio::available(&stale)?);
    }
    let copy = ledger(&dir.path().join("copy"))?;
    fs::copy(&path, &copy)?;
    let report = open_writer(&copy)?;
    assert!(audio::available(&report)?);
    report.execute(REPORT, [])?;
    for sql in [
        "INSERT INTO ledger_audio_events SELECT * FROM ledger_audio_events WHERE 0",
        UPDATE,
        DELETE,
        "DELETE FROM ledger_meta",
    ] {
        let error = report.execute(sql, []).unwrap_err().to_string();
        assert!(error.contains("codex_usage_native_v3"), "{error}");
    }
    let tx = report.unchecked_transaction()?;
    assert!(audio::install(&tx).is_err());
    tx.rollback()?;
    assert!(audio::available(&open_reader(&copy)?)?);
    Ok(())
}

#[test]
fn unregistered_sqlite_mutations_cannot_become_managed_evidence() -> Result<()> {
    for damage in [
        UPDATE,
        DELETE,
        "UPDATE ledger_audio_events SET owner_hash=printf('%064x',7)",
        "UPDATE ledger_audio_events SET call_hash=printf('%064x',9)",
        "INSERT INTO ledger_audio_events SELECT 1,printf('%064x',7),owner_hash,'',10,1,
         'extend','failed',NULL,NULL,NULL,0 FROM ledger_audio_events",
        "DROP TABLE ledger_audio_events",
    ] {
        let dir = tempfile::tempdir()?;
        let path = ledger(dir.path())?;
        let lock = owner(&path)?;
        let (db, refresh) = lock.startup_managed()?;
        seed(&db)?;
        drop((db, refresh, lock));
        let legacy = Connection::open(&path)?;
        assert!(
            legacy
                .execute(
                    "DELETE FROM ledger_meta WHERE key GLOB 'native_audio_*'",
                    []
                )
                .is_err()
        );
        legacy.execute(damage, [])?;
        drop(legacy);
        let reader = open_reader(&path)?;
        assert!(audio::available(&reader).is_err(), "{damage}");
        drop(reader);
        assert!(owner(&path)?.startup_managed().is_err(), "{damage}");
    }
    Ok(())
}

#[test]
fn publication_requires_active_adoption_and_unshadowed_evidence() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = ledger(dir.path())?;
    let lock = owner(&path)?;
    let (db, _refresh) = lock.startup_managed()?;
    seed(&db)?;
    for change in [
        "UPDATE ledger_meta SET key='native_v3_pending' WHERE key='native_v3_adopted'",
        "UPDATE ledger_meta SET value='{}' WHERE key='native_v3_adopted'",
        "CREATE TEMP TABLE ledger_audio_events AS SELECT * FROM main.ledger_audio_events",
        "CREATE TEMP TABLE ledger_meta AS SELECT * FROM main.ledger_meta",
        "DROP TRIGGER codex_writer_ledger_meta_update",
        "DROP TRIGGER usage_native_v3_ledger_meta_delete",
    ] {
        let tx = db.unchecked_transaction()?;
        tx.execute(change, [])?;
        assert!(audio::available(&tx).is_err(), "{change}");
        assert!(audio::install(&tx).is_err(), "{change}");
        tx.rollback()?;
        assert!(audio::available(&db)?);
    }
    Ok(())
}

#[test]
fn lookalike_schema_and_foreign_contract_are_not_repaired() -> Result<()> {
    for sql in [
        "CREATE TABLE ledger_audio_events (id INTEGER)",
        "CREATE VIEW ledger_audio_events AS SELECT 1",
        "CREATE TABLE LEDGER_AUDIO_EVENTS (id INTEGER)",
        "INSERT INTO ledger_meta VALUES ('native_audio_contract_v1','1')",
        "INSERT INTO ledger_meta VALUES ('native_audio_event_v1:1:x','[]')",
    ] {
        let dir = tempfile::tempdir()?;
        let path = ledger(dir.path())?;
        let db = open_writer(&path)?;
        db.execute(sql, [])?;
        let tx = db.unchecked_transaction()?;
        assert!(audio::available(&tx).is_err());
        assert!(audio::install(&tx).is_err());
        tx.rollback()?;
        drop(db);
        assert!(open_writer(&path).is_err());
    }
    Ok(())
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn fleet_has_one_transaction_of_authority_and_no_persistent_new_guards() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    for existing in [false, true] {
        let dir = tempfile::tempdir()?;
        let path = ledger(dir.path())?;
        let lock = owner(&path)?;
        let (db, refresh) = lock.startup_managed()?;
        if existing {
            seed(&db)?;
        }
        drop((db, refresh, lock));
        let source = fs::read(&path)?;
        let draft = tempfile::Builder::new()
            .prefix(".fleet-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(dir.path().canonicalize()?)?;
        let copy = usage_ledger::FleetDraft::copy(draft.path(), false, |_, out| {
            Ok(out.write_all(&source)?)
        })?;
        let target = copy.path().to_owned();
        let result = copy.merge(|tx| {
            if existing {
                tx.execute(UPDATE, [])?;
            } else {
                audio::install(tx)?;
                tx.execute_batch(
                    "INSERT INTO ledger_sources VALUES (1,'fleet:a','','','active','','',0,0,'',NULL,0,0,'','');
                     INSERT INTO ledger_generations VALUES (1,1,'gen',1,'trusted',0,0,'','',0,'',NULL);
                     INSERT INTO ledger_projects VALUES (1,'test','test','[]','');",
                )?;
                tx.execute(INSERT, [])?;
            }
            assert!(audio::available(tx)?);
            Ok(Some(()))
        })?;
        assert!(result.is_some());
        let report = open_writer(&target)?;
        assert!(audio::available(&report)?);
        assert!(report.execute(DELETE, []).is_err());
        report.execute(REPORT, [])?;
        assert_eq!(
            count(
                &report,
                "SELECT count(*) FROM main.sqlite_schema WHERE type='trigger' AND tbl_name='ledger_audio_events'"
            )?,
            0
        );
        assert_eq!(
            count(
                &report,
                "SELECT count(*) FROM main.sqlite_schema WHERE type='trigger' AND name GLOB 'usage_native_v3_*'"
            )?,
            108
        );
        assert_eq!(fs::read(&path)?, source);
    }
    Ok(())
}
