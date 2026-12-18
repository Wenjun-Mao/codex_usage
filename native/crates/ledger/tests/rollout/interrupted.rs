use super::{backups, ledger, owner};
use anyhow::Result;
use rusqlite::Connection;
use std::{fs, path::Path};
use usage_ledger::{
    ROLLOUT_RECEIPT, file_identity, open_reader, open_writer, revision, verify_snapshot,
};

fn empty_wal(path: &Path) -> Result<Connection> {
    let db = Connection::open(path)?;
    db.execute_batch("pragma page_size=4096; pragma journal_mode=wal")?;
    assert_eq!(path.metadata()?.len(), 4096);
    Ok(db)
}

#[test]
fn pristine_existing_wal_or_zero_length_file_is_adopted_in_place() -> Result<()> {
    for wal in [true, false] {
        let temp = tempfile::tempdir()?;
        let path = ledger(temp.path())?;
        if wal {
            drop(empty_wal(&path)?);
            assert!(usage_ledger::migrate(&path).is_err());
            assert!(open_writer(&path).is_err());
            assert!(owner(&path)?.startup().is_err());
        } else {
            fs::File::create_new(&path)?;
        }
        let identity = file_identity(&open_reader(&path)?)?;
        let lock = owner(&path)?;
        let (db, refresh) = lock.startup_managed()?;
        assert_eq!(file_identity(&db)?, identity);
        assert_eq!(revision(&db)?, 0);
        db.execute("insert into ledger_models values (1,'retained')", [])?;
        drop((db, refresh, lock));
        let state = path.with_file_name(ROLLOUT_RECEIPT);
        let raw = fs::read(&state)?;
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&raw)?["origin"],
            "Fresh"
        );
        let lock = owner(&path)?;
        let (db, _refresh) = lock.startup_managed()?;
        assert!(
            db.prepare("select 1 from ledger_models where model_key='retained'")?
                .exists([])?
        );
        assert_eq!(fs::read(&state)?, raw);
        assert!(backups(&path)?.is_empty());
    }
    Ok(())
}

#[test]
fn empty_looking_files_with_metadata_or_extra_bytes_are_not_fresh() -> Result<()> {
    for change in [
        "pragma application_id=23",
        "pragma user_version=17",
        "create table t(n); drop table t; vacuum",
        "extra page",
    ] {
        let temp = tempfile::tempdir()?;
        let path = ledger(temp.path())?;
        let db = empty_wal(&path)?;
        if change == "extra page" {
            drop(db);
            fs::File::options().write(true).open(&path)?.set_len(8192)?;
        } else {
            db.execute_batch(change)?;
            drop(db);
        }
        let before = fs::read(&path)?;
        assert!(owner(&path)?.startup_managed().is_err(), "{change}");
        assert_eq!(fs::read(&path)?, before, "{change}");
        assert!(!path.with_file_name(ROLLOUT_RECEIPT).exists());
        assert!(backups(&path)?.is_empty());
    }
    Ok(())
}

#[test]
fn empty_header_with_unexplained_sidecar_data_is_preserved() -> Result<()> {
    for suffix in ["-wal", "-journal"] {
        let temp = tempfile::tempdir()?;
        let path = ledger(temp.path())?;
        drop(empty_wal(&path)?);
        let before = fs::read(&path)?;
        let sidecar = path.with_file_name(format!("usage-ledger.sqlite3{suffix}"));
        fs::write(&sidecar, b"unresolved")?;
        assert!(owner(&path)?.startup_managed().is_err(), "{suffix}");
        assert_eq!(fs::read(&path)?, before);
        assert_eq!(fs::read(&sidecar)?, b"unresolved");
        assert!(!path.with_file_name(ROLLOUT_RECEIPT).exists());
        assert!(backups(&path)?.is_empty());
    }
    Ok(())
}

#[test]
fn one_page_main_does_not_hide_committed_foreign_wal_data() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let path = ledger(temp.path())?;
    let db = empty_wal(&path)?;
    db.execute_batch(
        "pragma wal_autocheckpoint=0; create table other(n); insert into other values(42)",
    )?;
    assert_eq!(path.metadata()?.len(), 4096);
    assert!(owner(&path)?.startup_managed().is_err());
    assert_eq!(
        db.query_row("select n from other", [], |r| r.get::<_, i64>(0))?,
        42
    );
    assert!(!path.with_file_name(ROLLOUT_RECEIPT).exists());
    assert!(backups(&path)?.is_empty());
    Ok(())
}

#[test]
fn pristine_wal_cannot_replace_an_adopted_ledger() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let path = ledger(temp.path())?;
    drop(open_writer(&path)?);
    drop(owner(&path)?.startup_managed()?);
    let state = path.with_file_name(ROLLOUT_RECEIPT);
    let raw = fs::read(&state)?;
    let saved = backups(&path)?;
    assert_eq!(saved.len(), 1);
    fs::rename(&path, path.with_file_name("retained.db"))?;
    drop(empty_wal(&path)?);
    let before = fs::read(&path)?;
    assert!(owner(&path)?.startup_managed().is_err());
    assert_eq!(fs::read(&path)?, before);
    assert_eq!(fs::read(&state)?, raw);
    assert_eq!(backups(&path)?, saved);
    verify_snapshot(&saved[0])?;
    Ok(())
}

#[test]
fn hard_linked_pending_receipt_is_never_trusted_or_unlinked() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let path = ledger(temp.path())?;
    let lock = owner(&path)?;
    let (db, refresh) = lock.startup_managed()?;
    db.execute_batch(
        "update ledger_meta set key='native_v3_pending' where key='native_v3_adopted'",
    )?;
    drop((db, refresh, lock));
    let state = path.with_file_name(ROLLOUT_RECEIPT);
    let alias = path.with_file_name(format!(".adoption-{}.tmp", uuid::Uuid::new_v4()));
    let raw = fs::read(&state)?;
    fs::hard_link(&state, &alias)?;
    assert!(owner(&path)?.startup_managed().is_err());
    assert_eq!(fs::read(&alias)?, raw);
    assert_eq!(fs::read(&state)?, raw);
    fs::remove_file(alias)?;
    drop(owner(&path)?.startup_managed()?);
    assert_eq!(fs::read(&state)?, raw);
    Ok(())
}
