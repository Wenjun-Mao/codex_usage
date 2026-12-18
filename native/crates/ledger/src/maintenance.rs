use super::{admission, privacy, schema::Catalog};
use anyhow::{Context, Result, ensure};
use rusqlite::Connection;
use std::{ffi::OsString, fs::File, path::Path};

fn lock_name(path: &Path, role: &str) -> std::path::PathBuf {
    let mut name = OsString::from(".");
    name.push(path.file_name().unwrap());
    name.push(format!(".{role}.lock"));
    path.with_file_name(name)
}

pub(crate) struct FileLease {
    file: File,
    owner: u32,
}

impl FileLease {
    pub(crate) fn verify(&self, path: &Path) -> Result<()> {
        privacy::secure_lock(path, &self.file)
    }
}

impl Drop for FileLease {
    fn drop(&mut self) {
        // A concurrent process launch can retain a duplicate until exec.
        // Unlock in the owning process instead of waiting for the last close.
        if self.owner == std::process::id() {
            let _ = fs2::FileExt::unlock(&self.file);
        }
    }
}

pub(crate) fn try_lock(path: &Path) -> Result<Option<FileLease>> {
    let file = privacy::create(path, false)?;
    match fs2::FileExt::try_lock_exclusive(&file) {
        Ok(()) => {
            let lease = FileLease {
                file,
                owner: std::process::id(),
            };
            lease.verify(path)?;
            Ok(Some(lease))
        }
        Err(e) if e.raw_os_error() == fs2::lock_contended_error().raw_os_error() => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub(crate) fn physical_lock(path: &Path) -> Result<Option<FileLease>> {
    try_lock(&lock_name(path, "maintenance"))
}

pub(crate) fn verify_physical(path: &Path, lock: &FileLease) -> Result<()> {
    lock.verify(&lock_name(path, "maintenance"))
}

/// RAII lease for a complete parser refresh. Does not replace the agent lock.
#[must_use]
pub struct RefreshLock {
    lease: FileLease,
}

impl RefreshLock {
    pub(crate) fn verify(&self, path: &Path) -> Result<()> {
        self.lease.verify(&lock_name(path, "refresh"))
    }
}

pub fn try_lock_refresh(path: &Path) -> Result<RefreshLock> {
    let path = privacy::canonical(path, true)?;
    privacy::check_files(&path, false)?;
    // A competing parser still fails immediately. Only our own final
    // NOOP/TRUNCATE window may briefly delay a new foreground parser.
    let activity = admission::Activity::new(&path);
    let _start = activity.parser_start().lock().unwrap();
    try_refresh(&path)?.context("ledger parser is busy")
}

pub(crate) fn try_refresh(path: &Path) -> Result<Option<RefreshLock>> {
    Ok(try_lock(&lock_name(path, "refresh"))?.map(|lease| RefreshLock { lease }))
}

/// Best-effort PASSIVE only, on an idle admitted writer owned by the agent.
/// Never takes an exclusive SQLite lock or truncates the WAL.
pub fn checkpoint(db: &Connection) -> Result<()> {
    if !admission::idle(db)? {
        return Ok(());
    }
    let timeout = db.query_row("pragma busy_timeout", [], |r| r.get::<_, u32>(0))?;
    db.busy_timeout(std::time::Duration::ZERO)?;
    let result = passive(db);
    db.busy_timeout(std::time::Duration::from_millis(timeout.into()))?;
    if let Err(error) = &result
        && let Some(sql) = error.downcast_ref::<rusqlite::Error>()
        && matches!(
            sql.sqlite_error_code(),
            Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
        )
    {
        return Ok(());
    }
    result
}

fn passive(db: &Connection) -> Result<()> {
    let path = privacy::canonical(
        Path::new(db.path().context("expected file-backed writer")?),
        false,
    )?;
    let Some(_guard) = physical_lock(&path)? else {
        return Ok(());
    };
    if !admission::idle(db)? {
        return Ok(());
    }
    let mode: String = db.query_row("pragma main.journal_mode", [], |r| r.get(0))?;
    ensure!(mode == "wal", "checkpoint requires WAL");
    Catalog::read(db)?.validate(db)?;
    if !reservation(db, &path)?.2 {
        return Ok(());
    }
    if admission::idle(db)? {
        db.query_row("pragma main.wal_checkpoint(passive)", [], |row| {
            row.get::<_, i64>(0)
        })?;
    }
    privacy::check_files(&path, true)?;
    Ok(())
}

pub(crate) fn reservation(db: &Connection, path: &Path) -> Result<(u64, u64, bool)> {
    let page_size = u64::from(db.query_row("pragma main.page_size", [], |r| r.get::<_, u32>(0))?);
    let pages = u64::from(db.query_row("pragma main.page_count", [], |r| r.get::<_, u32>(0))?);
    let growth = pages
        .saturating_mul(page_size)
        .saturating_sub(path.metadata()?.len());
    let free = fs2::available_space(path.parent().unwrap())?;
    Ok((growth, free, free >= growth.saturating_add(8 * page_size)))
}

#[cfg(all(test, unix))]
#[test]
fn duplicate_file_does_not_prolong_or_replace_a_lease() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("test.lock");
    let lease = try_lock(&path)?.unwrap();
    let inherited = lease.file.try_clone()?;
    assert!(try_lock(&path)?.is_none());
    drop(lease);
    let next = try_lock(&path)?.context("duplicate kept the old lease alive")?;
    drop(inherited);
    assert!(try_lock(&path)?.is_none());
    drop(next);
    assert!(try_lock(&path)?.is_some());
    Ok(())
}
