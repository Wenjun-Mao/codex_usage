use anyhow::Result;
use rusqlite::Connection;
use usage_ledger::{advance, checkpoint, identity, open_reader, open_writer, revision};

fn int(db: &Connection, sql: &str) -> i64 {
    db.query_row(sql, [], |r| r.get(0)).unwrap()
}

#[test]
fn fresh_atomic_revision_and_inspection() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("private/usage.sqlite3");
    assert!(open_reader(&path).is_err());
    assert!(!path.parent().unwrap().exists());
    let mut writer = open_writer(&path)?;
    assert_eq!(revision(&writer)?, 0);
    assert_eq!(int(&writer, "pragma foreign_keys"), 1);
    assert_eq!(int(&writer, "pragma synchronous"), 1);
    assert_eq!(int(&writer, "pragma busy_timeout"), 5000);
    assert_eq!(int(&writer, "select codex_usage_writer_epoch()"), 1);
    assert!(advance(&writer).is_err());
    let reader = open_reader(&path)?;
    assert!(reader.execute_batch("create table forbidden(x)").is_err());
    assert!(
        reader
            .query_row("select codex_usage_writer_epoch()", [], |r| r
                .get::<_, i64>(0))
            .is_err()
    );
    let tx = writer.transaction()?;
    assert_eq!(advance(&tx)?, 1);
    assert_eq!(revision(&reader)?, 0);
    tx.rollback()?;
    assert_eq!(revision(&writer)?, 0);
    let tx = writer.transaction()?;
    assert_eq!(advance(&tx)?, 1);
    tx.commit()?;
    assert_eq!(revision(&reader)?, 1);
    drop(reader);
    checkpoint(&writer)?;
    drop(writer);
    assert_eq!(revision(&open_writer(&path)?)?, 1);
    Ok(())
}

#[test]
fn engine() -> Result<()> {
    let engine = identity()?;
    println!("{engine}");
    assert_eq!(engine["version"], "3.54.1");
    assert_eq!(engine["source_id"], usage_ledger::SQLITE_SOURCE_ID);
    assert!(
        engine["compile_options"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "ENABLE_DBSTAT_VTAB")
    );
    Ok(())
}
