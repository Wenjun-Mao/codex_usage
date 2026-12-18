use anyhow::Result;
use rusqlite::Connection;
use std::{sync::mpsc, thread, time::Duration};
use usage_ledger::{advance, checkpoint, open_reader, open_writer, revision};

#[test]
fn admission_tracks_nested_handles_waiters_and_different_paths() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("usage.db");
    let first = open_writer(&path)?;
    let nested = open_writer(&path)?;
    let other = root.path().join("other.db");
    std::fs::create_dir(root.path().join("child"))?;
    let alias = root.path().join("child/../usage.db");
    let (ready, started) = mpsc::channel();
    let (entered, done) = mpsc::channel();
    let waiter = thread::spawn(move || -> Result<()> {
        let db = open_writer(&other)?;
        assert_eq!(revision(&db)?, 0);
        ready.send(())?;
        let mut writer = open_writer(&alias)?;
        entered.send(())?;
        let tx = writer.transaction()?;
        advance(&tx)?;
        tx.commit()?;
        Ok(())
    });
    started.recv_timeout(Duration::from_secs(5))?;
    assert!(done.recv_timeout(Duration::from_millis(100)).is_err());
    assert_eq!(revision(&open_reader(&path)?)?, 0);
    drop(first);
    assert!(done.recv_timeout(Duration::from_millis(100)).is_err());
    nested.close().unwrap();
    done.recv_timeout(Duration::from_secs(5))?;
    waiter.join().unwrap()?;
    assert_eq!(revision(&open_reader(&path)?)?, 1);
    Ok(())
}

fn frames(db: &Connection) -> Result<(i64, i64)> {
    Ok(db.query_row("pragma wal_checkpoint(noop)", [], |r| {
        Ok((r.get(1)?, r.get(2)?))
    })?)
}

#[test]
fn passive_checkpoint_defers_for_local_activity_and_respects_pinned_wal_readers() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("usage.db");
    let mut writer = open_writer(&path)?;
    writer.execute_batch("pragma wal_autocheckpoint=0")?;
    let tx = writer.transaction()?;
    assert!(checkpoint(&tx).is_err());
    advance(&tx)?;
    tx.commit()?;
    let dirty = frames(&writer)?;
    assert!(dirty.0 > dirty.1);
    let reader = open_reader(&path)?;
    checkpoint(&writer)?;
    assert_eq!(frames(&writer)?, dirty);
    drop(reader);
    let guard = std::fs::File::create(root.path().join(".usage.db.maintenance.lock"))?;
    fs2::FileExt::try_lock_exclusive(&guard)?;
    checkpoint(&writer)?;
    assert_eq!(frames(&writer)?, dirty);
    drop(guard);
    let pin = Connection::open(&path)?;
    pin.execute_batch("begin")?;
    assert_eq!(revision(&pin)?, 1);
    let tx = writer.transaction()?;
    advance(&tx)?;
    tx.commit()?;
    checkpoint(&writer)?;
    let partial = frames(&writer)?;
    assert!(partial.0 > partial.1 && partial.1 > 0);
    assert_eq!(revision(&pin)?, 1);
    drop(pin);
    checkpoint(&writer)?;
    assert_eq!(frames(&writer)?, (partial.0, partial.0));
    assert_eq!(
        writer.query_row("pragma busy_timeout", [], |r| r.get::<_, i64>(0))?,
        5000
    );
    assert!(root.path().join("usage.db-wal").metadata()?.len() > 0);
    assert_eq!(revision(&writer)?, 2);
    Ok(())
}

#[test]
fn competing_first_opens_publish_only_one_schema() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("nested/usage.sqlite3");
    let workers = 10;
    let start = std::sync::Arc::new(std::sync::Barrier::new(workers));
    let writers: Vec<_> = (0..workers)
        .map(|_| {
            let path = path.clone();
            let start = start.clone();
            thread::spawn(move || -> Result<i64> {
                start.wait();
                let mut db = open_writer(&path)?;
                let tx = db.transaction()?;
                let revision = advance(&tx)?;
                tx.commit()?;
                Ok(revision)
            })
        })
        .collect();
    let mut revisions = Vec::new();
    for writer in writers {
        revisions.push(writer.join().unwrap()?);
    }
    revisions.sort_unstable();
    assert_eq!(revisions, (1..=workers as i64).collect::<Vec<_>>());
    Ok(())
}

#[cfg(windows)]
#[test]
fn readers_survive_last_connection_sidecar_removal() -> Result<()> {
    use std::sync::Barrier;
    let root = tempfile::tempdir()?;
    let path = root.path().join("db");
    drop(open_writer(&path)?);
    // Closing the last WAL connection removes sidecars while the next
    // reader is validating their paths. No persistent connection or retry.
    let start = Barrier::new(2);
    thread::scope(|scope| -> Result<()> {
        let reader = scope.spawn(|| -> Result<()> {
            start.wait();
            let mut previous = 0;
            for _ in 0..260 {
                let current = revision(&open_reader(&path)?)?;
                assert!((previous..=120).contains(&current));
                previous = current;
                thread::sleep(Duration::from_micros(650));
            }
            Ok(())
        });
        start.wait();
        for expected in 1..=120 {
            let mut db = open_writer(&path)?;
            let tx = db.transaction()?;
            assert_eq!(advance(&tx)?, expected);
            tx.commit()?;
            thread::sleep(Duration::from_millis(1));
        }
        reader.join().unwrap()
    })?;
    assert_eq!(revision(&open_reader(&path)?)?, 120);
    Ok(())
}

#[cfg(windows)]
#[test]
fn disappearing_sidecars_do_not_admit_linked_or_nonfile_replacements() -> Result<()> {
    use std::fs;
    let root = tempfile::tempdir()?;
    let dir = root.path().join("private");
    let db = dir.join("db");
    let sentinel = root.path().join("unrelated");
    fs::write(&sentinel, b"do not touch")?;
    drop(open_writer(&db)?);
    for name in ["db-wal", "db-shm", "db-journal"] {
        let sidecar = dir.join(name);
        fs::hard_link(&sentinel, &sidecar)?;
        assert!(open_reader(&db).is_err());
        assert!(open_writer(&db).is_err());
        fs::remove_file(&sidecar)?;
        fs::create_dir(&sidecar)?;
        assert!(open_reader(&db).is_err());
        assert!(open_writer(&db).is_err());
        fs::remove_dir(&sidecar)?;
        drop(open_reader(&db)?);
        drop(open_writer(&db)?);
    }
    fs::hard_link(&db, dir.join("alias"))?;
    assert!(open_reader(&db).is_err());
    assert!(open_writer(&db).is_err());
    assert_eq!(fs::read(sentinel)?, b"do not touch");
    Ok(())
}

#[cfg(unix)]
#[test]
fn private_modes_and_no_alias_mutations() -> Result<()> {
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};
    let root = tempfile::tempdir()?;
    let dir = root.path().join("state");
    let path = dir.join("db");
    let db = open_writer(&path)?;
    db.execute_batch("insert into ledger_models values(1,'m')")?;
    let mode = |path: &std::path::Path| path.metadata().unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&dir), 0o700);
    for name in ["db", "db-shm", "db-wal"] {
        let file = dir.join(name);
        assert_eq!(mode(&file), 0o600);
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644))?;
    }
    drop(open_writer(&path)?);
    for name in ["db", "db-shm", "db-wal"] {
        assert_eq!(mode(&dir.join(name)), 0o600);
    }
    drop(db);
    let target = root.path().join("sentinel");
    fs::write(&target, b"unrelated")?;
    fs::set_permissions(&target, fs::Permissions::from_mode(0o640))?;
    for name in ["alias", "db-shm", "db-wal", "db-journal"] {
        let link = dir.join(name);
        symlink(&target, &link)?;
        let actual = if name == "alias" { &link } else { &path };
        assert!(open_writer(actual).is_err());
        assert!(open_reader(actual).is_err());
        assert_eq!(mode(&target), 0o640);
        fs::remove_file(link)?;
    }
    symlink(&dir, root.path().join("alias"))?;
    assert!(open_writer(&root.path().join("alias/db")).is_err());
    fs::hard_link(&path, dir.join("second-db"))?;
    assert!(open_writer(&path).is_err());
    fs::remove_file(dir.join("second-db"))?;
    symlink(&target, dir.join(".db.refresh.lock"))?;
    assert!(usage_ledger::try_lock_refresh(&path).is_err());
    assert_eq!(mode(&target), 0o640);
    assert_eq!(fs::read(&target)?, b"unrelated");
    Ok(())
}
