//! A pathname alone must not name reusable work. Check the file bound to the
//! active SQLite handle, including on the writer that publishes a receipt.
use anyhow::{Context, Result, ensure};
use rusqlite::Connection;
use std::path::Path;

pub fn file_identity(db: &Connection) -> Result<String> {
    let path = Path::new(db.path().context("database has no path")?);
    let meta = path.symlink_metadata()?;
    ensure!(meta.is_file(), "expected a regular database file");
    file_id(db, path, &meta)
}

#[cfg(unix)]
fn file_id(db: &Connection, _: &Path, meta: &std::fs::Metadata) -> Result<String> {
    use rusqlite::ffi;
    use std::os::unix::fs::MetadataExt;
    let mut moved = 1_i32;
    // SAFETY: the shared borrow keeps the handle open. HAS_MOVED requires
    // writable storage for exactly one int and does not retain the pointer.
    let rc = unsafe {
        ffi::sqlite3_file_control(
            db.handle(),
            c"main".as_ptr(),
            ffi::SQLITE_FCNTL_HAS_MOVED,
            std::ptr::addr_of_mut!(moved).cast(),
        )
    };
    ensure!(
        rc == ffi::SQLITE_OK && moved == 0,
        "ledger changed while open"
    );
    Ok(format!("{}:{}", meta.dev(), meta.ino()))
}

#[cfg(windows)]
fn file_id(_: &Connection, path: &Path, _: &std::fs::Metadata) -> Result<String> {
    use std::{fs::File, mem::MaybeUninit, os::windows::io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    // SQLite's standard Win32 VFS holds its file open without sharing DELETE.
    let file = File::open(path)?;
    let mut slot = MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::uninit();
    // SAFETY: file is live and output is read only on API success.
    let info = unsafe {
        ensure!(
            GetFileInformationByHandle(file.as_raw_handle(), slot.as_mut_ptr()) != 0,
            "cannot establish ledger identity"
        );
        slot.assume_init()
    };
    Ok(format!(
        "{}:{}:{}",
        info.dwVolumeSerialNumber, info.nFileIndexHigh, info.nFileIndexLow
    ))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    #[test]
    fn renamed_handle_cannot_claim_replacement() -> Result<()> {
        let t = tempfile::tempdir()?;
        let p = t.path().join("ledger");
        let db = Connection::open(&p)?;
        db.execute_batch("create table test(n);begin;select * from test")?;
        let old = file_identity(&db)?;
        std::fs::rename(&p, t.path().join("former"))?;
        let new = Connection::open(&p)?;
        assert!(file_identity(&db).is_err());
        assert_ne!(file_identity(&new)?, old);
        Ok(())
    }
}
