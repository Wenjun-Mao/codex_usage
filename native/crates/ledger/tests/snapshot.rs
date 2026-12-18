use anyhow::Result;
use serde_json::Value;
use std::fs;
use usage_ledger::{advance, create_snapshot, open_reader, open_writer, revision, verify_snapshot};

#[test]
fn snapshot_includes_wal_and_is_independently_restorable() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let source = temp.path().join("source.db");
    let target = temp.path().join("private/backup.db");
    let mut db = open_writer(&source)?;
    db.execute_batch("pragma wal_autocheckpoint=0")?;
    let tx = db.transaction()?;
    tx.execute("insert into ledger_models values(1,'m')", [])?;
    advance(&tx)?;
    tx.commit()?;
    let receipt = create_snapshot(&source, &target)?;
    assert_eq!(verify_snapshot(&receipt)?["ledger_revision"], 1);
    let tx = db.transaction()?;
    advance(&tx)?;
    tx.commit()?;
    assert_eq!(revision(&open_reader(&target)?)?, 1);
    let restore = temp.path().join("restore/working.db");
    create_snapshot(&target, &restore)?;
    let copy = open_writer(&restore)?;
    let model: String = copy.query_row("select model_key from ledger_models", [], |r| r.get(0))?;
    assert_eq!(model, "m");
    assert_eq!(revision(&copy)?, 1);
    assert_eq!(revision(&db)?, 2);
    assert!(create_snapshot(&source, &source).is_err());
    assert!(create_snapshot(&source, &target).is_err());
    assert!(create_snapshot(&source, &temp.path().join("private/other.db")).is_err());
    assert_eq!(verify_snapshot(&receipt)?["ledger_revision"], 1);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            target.parent().unwrap().metadata()?.permissions().mode() & 0o777,
            0o700
        );
        for file in [&receipt, &target] {
            assert_eq!(file.metadata()?.permissions().mode() & 0o777, 0o600);
        }
    }
    Ok(())
}

#[test]
fn tampering_and_unsealed_sidecar_fail_verification() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let source = temp.path().join("source.db");
    drop(open_writer(&source)?);
    let dest = temp.path().join("private/backup.db");
    let receipt = create_snapshot(&source, &dest)?;
    let manifest: Value = serde_json::from_slice(&fs::read(&receipt)?)?;
    for key in [
        "ledger_revision",
        "sources",
        "usage_events",
        "schema_version",
        "size_bytes",
    ] {
        let mut other = manifest.clone();
        other[key] = Value::from(42);
        fs::write(&receipt, serde_json::to_vec(&other)?)?;
        assert!(verify_snapshot(&receipt).is_err());
    }
    fs::write(&receipt, serde_json::to_vec(&manifest)?)?;
    let sidecar = dest.with_file_name("backup.db-wal");
    fs::write(&sidecar, b"not sealed")?;
    assert!(verify_snapshot(&receipt).is_err());
    fs::remove_file(sidecar)?;
    let mut contents = fs::read(&dest)?;
    contents[60] ^= 1;
    fs::write(dest, contents)?;
    assert!(
        verify_snapshot(&receipt)
            .unwrap_err()
            .to_string()
            .contains("hash/size")
    );
    Ok(())
}

#[test]
fn bad_foreign_key_leaves_no_success_receipt() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let source = temp.path().join("source.db");
    let db = open_writer(&source)?;
    db.execute_batch(
        "pragma foreign_keys=off;
        insert into quota_provenance values ('missing','fake','live')",
    )?;
    let dest = temp.path().join("private/backup.db");
    assert!(
        create_snapshot(&source, &dest)
            .unwrap_err()
            .to_string()
            .contains("foreign-key")
    );
    assert!(!dest.with_file_name("snapshot.json").exists());
    assert!(create_snapshot(&source, &dest).is_err());
    Ok(())
}
