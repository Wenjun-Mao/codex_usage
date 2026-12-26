use crate::paths::{DATA, LEDGER};
use anyhow::{Context, Result, ensure};
use chrono::{SecondsFormat, Utc};
use rusqlite::{
    Connection, OpenFlags, OptionalExtension,
    backup::{Backup, StepResult},
};
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};

#[cfg(unix)]
fn identity(path: &Path) -> Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let meta = path.symlink_metadata()?;
    ensure!(meta.is_file() && meta.nlink() == 1, "invalid review source");
    Ok((meta.dev(), meta.ino()))
}

#[cfg(windows)]
fn identity(path: &Path) -> Result<(u64, u64)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let file = fs::File::open(path)?;
    let mut info = std::mem::MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::uninit();
    // SAFETY: file owns the live handle and info is writable for this call.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    // SAFETY: GetFileInformationByHandle initialized the output on success.
    let info = unsafe { info.assume_init() };
    ensure!(info.nNumberOfLinks == 1, "invalid review source");
    Ok((
        u64::from(info.dwVolumeSerialNumber),
        u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow),
    ))
}

// A failed capture changes freshness, not necessarily the ledger revision.
// Ignore unfinished attempts, and never substitute a failed run's timestamp.
fn capture(db: &Connection) -> Result<Value> {
    let latest = db
        .query_row(
            "SELECT outcome, completed_at FROM capture_runs
         WHERE completed_at IS NOT NULL ORDER BY run_id DESC LIMIT 1",
            [],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()?;
    let (stamp, failed) = match latest {
        None => (None, false),
        Some((outcome, stamp)) if outcome == "success" => (Some(stamp), false),
        Some(_) => (
            db.query_row(
                "SELECT completed_at FROM capture_runs WHERE completed_at IS NOT NULL
             AND outcome='success' ORDER BY run_id DESC LIMIT 1",
                [],
                |row| row.get::<_, String>(0),
            )
            .optional()?,
            true,
        ),
    };
    Ok(json!({"capturedAt":stamp, "captureFailed":failed}))
}

pub fn receipt(database: &Path) -> Result<Value> {
    let reader = usage_ledger::open_reader(database)?;
    let tx = reader.unchecked_transaction()?;
    capture(&tx)
}

fn copy(reader: &Connection, destination: &Path) -> Result<()> {
    let mut writer = Connection::open_with_flags(
        destination,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_NOFOLLOW
            | OpenFlags::SQLITE_OPEN_PRIVATE_CACHE,
    )?;
    writer.execute_batch("PRAGMA trusted_schema=off; PRAGMA synchronous=full;")?;
    let deadline = Instant::now() + Duration::from_secs(60);
    {
        let backup = Backup::new(reader, &mut writer)?;
        loop {
            let step = backup.step(4096)?;
            ensure!(Instant::now() < deadline, "snapshot backup timed out");
            match step {
                StepResult::Done => break,
                StepResult::More => (),
                StepResult::Busy | StepResult::Locked => {
                    std::thread::sleep(Duration::from_millis(20))
                }
                _ => anyhow::bail!("unknown SQLite backup state"),
            }
        }
    }
    writer.close().map_err(|(_, err)| err)?;
    Ok(())
}

pub fn backup(source: &Path, home: &Path, prior: Option<&Value>) -> Result<Value> {
    backup_checked(source, home, prior, |_| Ok(None))
}

/// The private host binds audio and independent recovery evidence to the revision.
/// Standalone review profiles retain their original three-field signature.
pub(super) fn backup_checked(
    source: &Path,
    home: &Path,
    prior: Option<&Value>,
    stamp: impl Fn(&Connection) -> Result<Option<[String; 2]>>,
) -> Result<Value> {
    let id = identity(source)?;
    let reader = usage_ledger::open_reader(source)?;
    let tx = reader.unchecked_transaction()?;
    let revision = usage_ledger::revision(&tx)?;
    // Check the open SQLite handle as well as the name. Path-only checks
    // cannot detect a temporary replacement between the two stat calls.
    let opened = usage_ledger::file_identity(&tx)?;
    let mut signature = json!([id.0, id.1, revision]);
    if let Some(stamps) = stamp(&tx)? {
        signature
            .as_array_mut()
            .unwrap()
            .extend(stamps.map(Value::String));
    }
    let mut result = capture(&tx)?;
    ensure!(identity(source)? == id, "source changed while opening");
    if Some(&signature) == prior {
        result["unchanged"] = json!(true);
        return Ok(result);
    }

    let directory = home.join(DATA);
    let builder = fs::DirBuilder::new();
    #[cfg(unix)]
    let builder = {
        use std::os::unix::fs::DirBuilderExt;
        let mut private = builder;
        private.mode(0o700);
        private
    };
    builder
        .create(&directory)
        .context("snapshot requires a fresh directory")?;
    // Don't expose a partially copied ledger, including after interruption.
    let pending = tempfile::NamedTempFile::new_in(&directory)?.into_temp_path();
    copy(&tx, &pending)?;
    ensure!(
        identity(source)? == id && usage_ledger::file_identity(&tx)? == opened,
        "source replaced during backup"
    );
    tx.rollback()?;
    pending.persist_noclobber(directory.join(LEDGER))?;
    result["signature"] = signature;
    result["copiedAt"] = json!(Utc::now().to_rfc3339_opts(SecondsFormat::Micros, false));
    Ok(result)
}
