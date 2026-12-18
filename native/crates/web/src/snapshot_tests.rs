use super::{paths::*, snapshot::*};
use anyhow::Result;
use rusqlite::Connection;
use serde_json::json;
use std::fs;

const ID: &str = "0123456789abcdef0123456789abcdef";
const OLD: &str = "2024-01-01T00:00:00+00:00";

fn record(db: &Connection, outcome: &str, completed: Option<&str>) -> Result<()> {
    db.execute(
        "INSERT INTO capture_runs
        (request_kind,started_at,completed_at,outcome,ledger_revision,stats_json,error)
        VALUES ('manual',?1,?2,?3,0,'{}','')",
        (OLD, completed, outcome),
    )?;
    Ok(())
}

#[test]
fn wal_backup_and_old_marker_capture_recovery() -> Result<()> {
    let root = tempfile::tempdir()?;
    let sandbox = Sandbox::new(root.path().into())?;
    let name = format!("snapshot-{ID}");
    fs::create_dir(root.path().join(&name))?;
    let home = sandbox.home(root.path(), &name)?;
    assert!(home.mac && !home.combined);
    let source = root.path().join("source.sqlite3");
    let writer = usage_ledger::open_writer(&source)?;
    assert_eq!(
        receipt(&source)?,
        json!({"capturedAt":null,"captureFailed":false})
    );
    record(&writer, "error", Some(OLD))?;
    assert_eq!(
        receipt(&source)?,
        json!({"capturedAt":null,"captureFailed":true})
    );
    record(&writer, "success", Some(OLD))?;
    record(&writer, "running", None)?;
    let pending = writer.unchecked_transaction()?;
    record(&pending, "error", Some("2026-12-01T12:00:00Z"))?;
    let copied = backup(&source, &home.path, None)?;
    assert_eq!(copied["capturedAt"], OLD);
    assert_eq!(copied["captureFailed"], false);
    assert_eq!(copied["signature"][2], usage_ledger::revision(&writer)?);
    let _: chrono::DateTime<chrono::Utc> = copied["copiedAt"].as_str().unwrap().parse()?;
    let database = sandbox.database(&home)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(database.metadata()?.permissions().mode() & 0o777, 0o600);
        assert_eq!(
            database.parent().unwrap().metadata()?.permissions().mode() & 0o777,
            0o700
        );
    }
    pending.commit()?;
    let next = root.path().canonicalize()?.join("next");
    fs::create_dir(&next)?;
    let unchanged = backup(&source, &next, copied.get("signature"))?;
    assert_eq!(
        unchanged,
        json!({"unchanged":true,"capturedAt":OLD,"captureFailed":true})
    );
    assert!(!next.join(DATA).exists());
    assert_eq!(
        receipt(&database)?,
        json!({"capturedAt":OLD,"captureFailed":false})
    );
    assert!(backup(&source, &home.path, None).is_err());

    let tx = writer.unchecked_transaction()?;
    usage_ledger::advance(&tx)?;
    tx.commit()?;
    let changed = backup(&source, &next, copied.get("signature"))?;
    assert_ne!(changed["signature"], copied["signature"]);
    assert_eq!(changed["captureFailed"], true);
    Ok(())
}

#[test]
fn same_revision_different_source_is_not_unchanged() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut prior = None;
    for name in ["one", "two"] {
        let path = root.path().canonicalize()?.join(name);
        fs::create_dir(&path)?;
        let source = root.path().join(format!("{name}.sqlite3"));
        drop(usage_ledger::open_writer(&source)?);
        let copied = backup(&source, &path, prior.as_ref())?;
        assert!(copied["signature"].is_array());
        prior = Some(copied["signature"].clone());
    }
    Ok(())
}

#[test]
fn only_exact_existing_generations() -> Result<()> {
    let root = tempfile::tempdir()?;
    let sandbox = Sandbox::new(root.path().into())?;
    assert!(sandbox.checked(&root.path().join("..")).is_err());
    assert!(sandbox.checked(root.path().parent().unwrap()).is_err());
    assert!(
        sandbox
            .home(root.path(), &format!("snapshot-{ID}"))
            .is_err()
    );
    for machine in ["all", "remote-a", "remote-b", "mac", "remote-c", "ALL"] {
        let generation = format!("fleet-{ID}/{machine}");
        fs::create_dir_all(root.path().join(&generation))?;
        let result = sandbox.home(root.path(), &generation);
        if matches!(machine, "all" | "remote-a" | "remote-b") {
            let home = result?;
            assert!(!home.mac);
            assert_eq!(home.combined, machine == "all");
        } else {
            assert!(result.is_err());
        }
    }
    for name in [
        format!("snapshot-{ID}/all"),
        format!("snapshot-{}", ID.to_uppercase()),
        format!("fleet-{ID}"),
        format!("fleet-{ID}/all/.."),
        format!("snapshot-{ID}x"),
        format!("snapshot-{ID}\n"),
    ] {
        // A control character isn't a legal NTFS name through Win32. Still
        // send it to the validator rather than failing while staging it.
        if !(cfg!(windows) && name.ends_with('\n')) {
            fs::create_dir_all(root.path().join(&name))?;
        }
        assert!(sandbox.home(root.path(), &name).is_err());
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn no_directory_file_or_sidecar_redirection() -> Result<()> {
    use std::os::unix::fs::symlink;
    let root = tempfile::tempdir()?;
    let sandbox = Sandbox::new(root.path().into())?;
    let real = root.path().join("real");
    fs::create_dir(&real)?;
    let name = format!("snapshot-{ID}");
    let path = root.path().join(&name);
    symlink(&real, &path)?;
    assert!(sandbox.home(root.path(), &name).is_err());
    fs::remove_file(&path)?;
    fs::create_dir(&path)?;
    let home = sandbox.home(root.path(), &name)?;
    let source = real.join(LEDGER);
    drop(usage_ledger::open_writer(&source)?);
    symlink(&real, path.join(DATA))?;
    assert!(sandbox.database(&home).is_err());
    assert!(backup(&source, &path, None).is_err());
    fs::remove_file(path.join(DATA))?;
    fs::create_dir(path.join(DATA))?;
    let ledger = path.join(DATA).join(LEDGER);
    symlink(&source, &ledger)?;
    assert!(sandbox.database(&home).is_err());
    fs::remove_file(&ledger)?;
    fs::hard_link(&source, &ledger)?;
    assert!(receipt(&ledger).is_err());
    fs::remove_file(&ledger)?;
    symlink(&ledger, real.join(format!("{LEDGER}-journal")))?;
    assert!(backup(&source, &real, None).is_err());
    assert!(!ledger.exists());
    Ok(())
}
