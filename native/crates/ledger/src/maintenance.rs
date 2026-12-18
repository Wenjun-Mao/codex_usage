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

pub(crate) fn try_lock(path: &Path) -> Result<Option<File>> {
    let file = privacy::create(path, false)?;
    match fs2::FileExt::try_lock_exclusive(&file) {
        Ok(()) => {
            privacy::secure_lock(path, &file)?;
            Ok(Some(file))
        }
        Err(e) if e.raw_os_error() == fs2::lock_contended_error().raw_os_error() => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub(crate) fn physical_lock(path: &Path) -> Result<Option<File>> {
    try_lock(&lock_name(path, "maintenance"))
}

pub(crate) fn verify_physical(path: &Path, lock: &File) -> Result<()> {
    privacy::secure_lock(&lock_name(path, "maintenance"), lock)
}

/// RAII lease for a complete parser refresh. Does not replace the agent lock.
#[must_use]
pub struct RefreshLock {
    _file: File,
}

impl RefreshLock {
    pub(crate) fn verify(&self, path: &Path) -> Result<()> {
        privacy::secure_lock(&lock_name(path, "refresh"), &self._file)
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
    Ok(try_lock(&lock_name(path, "refresh"))?.map(|file| RefreshLock { _file: file }))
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
