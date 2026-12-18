use anyhow::Result;
use rusqlite::{Connection, config::DbConfig};
use std::{fs::File, path::PathBuf};
use usage_ledger::{CollectorLock, open_reader, open_writer, try_lock_refresh};

struct Fixture {
    owner: CollectorLock,
    path: PathBuf,
    _temp: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Result<Self> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path().join(".codex-usage");
        std::fs::create_dir(&dir)?;
        let owner = CollectorLock::try_acquire(&dir)?.unwrap();
        let (db, _refresh) = owner.startup()?;
        db.execute_batch("create table test(id integer primary key, data blob)")?;
        drop(db);
        Ok(Self {
            path: dir.join("usage-ledger.sqlite3"),
            owner,
            _temp: temp,
        })
    }

    fn append(&self) -> Result<()> {
        let db = open_writer(&self.path)?;
        db.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)?;
        db.execute_batch(
            "pragma wal_autocheckpoint=0; insert into test(data) values(zeroblob(65536))",
        )?;
        Ok(())
    }

    #[cfg(unix)]
    fn wal(&self) -> PathBuf {
        self.path.with_file_name("usage-ledger.sqlite3-wal")
    }
}

#[test]
fn ordinary_progress_keeps_the_allocation_unless_under_pressure() -> Result<()> {
    let f = Fixture::new()?;
    f.append()?;
    let result = f.owner.checkpoint(false)?;
    assert!(result.finished());
    if result.free_bytes.unwrap() >= 512 * 1024 * 1024 {
        assert_eq!(result.outcome, "complete");
        assert_eq!(result.mode, "PASSIVE");
        assert_eq!(result.wal_after, result.wal_before);
        assert!(result.wal_after > 0);
        assert_eq!(f.owner.checkpoint(true)?.outcome, "reclaimed");
    } else {
        assert_eq!(result.outcome, "reclaimed");
    }
    Ok(())
}

#[test]
fn blocked_progress_retries_without_creating_writer_activity() -> Result<()> {
    let f = Fixture::new()?;
    let blocker = Connection::open(&f.path)?;
    blocker.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)?;
    blocker.execute_batch("begin; select * from test")?;
    f.append()?;
    let stamp = f.owner.generation();
    let partial = f.owner.checkpoint(true)?;
    assert_eq!(partial.outcome, "partial");
    assert_eq!(partial.mode, "PASSIVE");
    assert!(partial.log_frames.unwrap() > partial.checkpointed_frames.unwrap());
    assert!(partial.wal_after > 0);
    assert!(!partial.finished());
    drop(blocker);
    let result = f.owner.checkpoint(true)?;
    assert_eq!(result.outcome, "reclaimed");
    assert_eq!(result.mode, "TRUNCATE");
    assert_eq!(result.wal_after, 0);
    assert!(result.finished());
    assert_eq!(f.owner.generation(), stamp);
    assert_eq!(f.owner.checkpoint(true)?.outcome, "absent");
    let db = open_reader(&f.path)?;
    assert_eq!(
        db.query_row("select length(data) from test", [], |r| r.get::<_, i64>(0))?,
        65536
    );
    Ok(())
}

#[test]
fn readers_writers_and_physical_maintenance_defer_without_waiting() -> Result<()> {
    let f = Fixture::new()?;
    f.append()?;
    let initial = f.owner.generation();
    let reader = open_reader(&f.path)?;
    assert_eq!(f.owner.checkpoint(true)?.outcome, "deferred");
    drop(reader);
    let writer = open_writer(&f.path)?;
    writer.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)?;
    assert_eq!(f.owner.checkpoint(true)?.outcome, "deferred");
    drop(writer);
    assert_ne!(initial, f.owner.generation());
    let guard = File::create(
        f.path
            .with_file_name(".usage-ledger.sqlite3.maintenance.lock"),
    )?;
    fs2::FileExt::try_lock_exclusive(&guard)?;
    assert_eq!(f.owner.checkpoint(true)?.outcome, "busy");
    drop(guard);
    let parser = try_lock_refresh(&f.path)?;
    let deferred = f.owner.checkpoint(true)?;
    assert_eq!(deferred.outcome, "reclaim_deferred");
    assert_eq!(deferred.mode, "PASSIVE");
    assert_eq!(deferred.wal_before, deferred.wal_after);
    assert!(deferred.wal_after > 0);
    drop(parser);
    assert_eq!(f.owner.checkpoint(true)?.outcome, "reclaimed");
    Ok(())
}

#[test]
fn unrelated_connection_holds_exclusive_fence_even_after_passive() -> Result<()> {
    let f = Fixture::new()?;
    f.append()?;
    let other = Connection::open(&f.path)?;
    other.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)?;
    other.execute_batch("begin immediate")?;
    let blocked = f.owner.checkpoint(true)?;
    assert!(!blocked.finished());
    assert_eq!(blocked.wal_before, blocked.wal_after);
    other.execute_batch("insert into test(data) values(zeroblob(1)); commit")?;
    drop(other);
    assert_eq!(f.owner.checkpoint(true)?.outcome, "reclaimed");
    assert_eq!(
        open_reader(&f.path)?.query_row("select count(*) from test", [], |r| r.get::<_, i64>(0))?,
        2
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn invalidated_lock_or_database_never_reclaims_replacement() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    for name in ["agent.lock", "usage-ledger.sqlite3"] {
        let f = Fixture::new()?;
        let path = f.path.with_file_name(name);
        std::fs::rename(&path, f.path.with_file_name("former"))?;
        if name == "agent.lock" {
            File::create(path)?;
        } else {
            open_writer(&path)?
                .execute_batch("create table test(id integer primary key, data blob)")?;
        }
        f.append()?;
        std::fs::set_permissions(&f.path, std::fs::Permissions::from_mode(0o644))?;
        let bytes = std::fs::read(f.wal())?;
        assert!(!bytes.is_empty());
        assert!(f.owner.checkpoint(true).is_err());
        assert_eq!(f.path.metadata()?.permissions().mode() & 0o777, 0o644);
        assert_eq!(std::fs::read(f.wal())?, bytes);
    }
    Ok(())
}
