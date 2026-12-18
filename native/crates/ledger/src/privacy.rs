//! Private database, sidecar and maintenance paths (ADR 0068).
use anyhow::{Context, Result, ensure};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::ErrorKind;
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
#[cfg(windows)]
#[path = "windows.rs"]
mod windows;

pub(crate) fn inspect(path: &Path, directory: bool) -> Result<Option<Metadata>> {
    let info = match path.symlink_metadata() {
        Ok(info) => info,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        if directory {
            info.is_dir()
        } else {
            info.is_file()
        },
        "ledger requires nonsymlink directories and regular files"
    );
    #[cfg(unix)]
    {
        // SAFETY: geteuid has no parameters or preconditions.
        ensure!(
            info.uid() == unsafe { libc::geteuid() },
            "ledger state has a different owner"
        );
        ensure!(
            directory || info.nlink() == 1,
            "refusing hard-linked ledger state"
        );
        ensure!(
            !directory || info.mode() & 0o1000 == 0,
            "refusing shared directory"
        );
    }
    #[cfg(windows)]
    {
        windows::inspect_handle(path, directory, false)?;
    }
    Ok(Some(info))
}

#[cfg(unix)]
fn secure(path: &Path, info: &Metadata) -> Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let mode = if info.is_dir() { 0o700 } else { 0o600 };
    if info.mode() & 0o7777 == mode {
        return Ok(());
    }
    // Never open/close another ordinary fd to an SQLite database or SHM file:
    // close would release *all* this process's POSIX record locks on that inode.
    let name = CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: name is a live NUL-terminated pathname for the duration of the call.
    let rc = unsafe {
        libc::fchmodat(
            libc::AT_FDCWD,
            name.as_ptr(),
            mode as libc::mode_t,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if rc != 0 {
        let error = std::io::Error::last_os_error();
        #[cfg(target_os = "linux")]
        if error.raw_os_error() == Some(libc::ENOTSUP) {
            use std::os::fd::AsRawFd;
            use std::os::unix::fs::PermissionsExt;
            let fd = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_PATH | libc::O_NOFOLLOW)
                .open(path)?;
            let pinned = fd.metadata()?;
            ensure!(
                pinned.dev() == info.dev() && pinned.ino() == info.ino(),
                "ledger file changed"
            );
            fs::set_permissions(
                format!("/proc/self/fd/{}", fd.as_raw_fd()),
                fs::Permissions::from_mode(mode),
            )?;
            return Ok(());
        }
        return Err(error.into());
    }
    Ok(())
}

#[cfg(windows)]
fn secure(path: &Path, info: &Metadata) -> Result<()> {
    windows::inspect_handle(path, info.is_dir(), true)
}

pub(crate) fn mkdir(path: &Path, recursive: bool) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    builder.mode(0o700);
    builder.recursive(recursive).create(path)?;
    let info = inspect(path, true)?.context("missing state directory")?;
    secure(path, &info)
}

pub(crate) fn create(path: &Path, exclusive: bool) -> Result<File> {
    if !exclusive {
        inspect(path, false)?;
    }
    let mut options = OpenOptions::new();
    options
        .read(true)
        .write(true)
        .create(true)
        .create_new(exclusive);
    #[cfg(unix)]
    options
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    let info = inspect(path, false)?.context("private file disappeared")?;
    if exclusive {
        secure(path, &info)?;
    }
    Ok(file)
}

/// Publish a synced receipt in one namespace operation. Linking then unlinking
/// can strand a two-link receipt that privacy checks must reject on restart.
pub(crate) fn publish_new(temp: &Path, receipt: &Path) -> Result<()> {
    ensure!(
        temp.parent() == receipt.parent(),
        "receipt directory changed"
    );
    inspect(temp, false)?.context("missing receipt candidate")?;

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        use std::{ffi::CString, os::unix::ffi::OsStrExt};
        let old = CString::new(temp.as_os_str().as_bytes())?;
        let new = CString::new(receipt.as_os_str().as_bytes())?;
        #[cfg(target_os = "macos")]
        // SAFETY: both NUL-terminated paths live through the exclusive rename.
        let rc = unsafe { libc::renamex_np(old.as_ptr(), new.as_ptr(), libc::RENAME_EXCL) };
        #[cfg(target_os = "linux")]
        // SAFETY: same lifetime guarantees. Use the syscall to avoid a glibc
        // 2.28 requirement and fail closed on unsupported kernels/filesystems.
        let rc = unsafe {
            libc::syscall(
                libc::SYS_renameat2,
                libc::AT_FDCWD,
                old.as_ptr(),
                libc::AT_FDCWD,
                new.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        if rc != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(())
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW};
        let wide = |path: &Path| -> Result<Vec<u16>> {
            let mut name: Vec<_> = path.as_os_str().encode_wide().collect();
            ensure!(!name.contains(&0), "invalid receipt path");
            name.push(0);
            Ok(name)
        };
        let old = wide(temp)?;
        let new = wide(receipt)?;
        // SAFETY: both UTF-16 paths are NUL terminated and live through the
        // call. Neither replacement nor a copy/delete fallback is enabled.
        if unsafe { MoveFileExW(old.as_ptr(), new.as_ptr(), MOVEFILE_WRITE_THROUGH) } == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(())
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    anyhow::bail!("exclusive receipt publication is unsupported on this platform")
}

pub(crate) fn secure_lock(path: &Path, file: &File) -> Result<()> {
    let current = inspect(path, false)?.context("maintenance lock disappeared")?;
    #[cfg(unix)]
    {
        let held = file.metadata()?;
        ensure!(
            held.nlink() == 1 && held.dev() == current.dev() && held.ino() == current.ino(),
            "maintenance lock changed"
        );
    }
    #[cfg(windows)]
    windows::verify_lock(path, file)?;
    secure(path, &current)
}

pub(crate) fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

pub(crate) fn check_files(path: &Path, restrict: bool) -> Result<bool> {
    let main = inspect(path, false)?;
    let mut files = vec![];
    for suffix in ["-wal", "-shm", "-journal"] {
        let other = sidecar(path, suffix);
        #[cfg(unix)]
        let observed = inspect(&other, false)?;
        #[cfg(windows)]
        let observed = windows::sidecar(&other, false)?;
        if let Some(info) = observed {
            ensure!(
                main.as_ref().is_some_and(|m| m.len() != 0) || info.len() == 0,
                "orphaned SQLite sidecar"
            );
            files.push((other, info));
        }
    }
    if restrict {
        if let Some(info) = &main {
            secure(path, info)?;
        }
        #[cfg(windows)]
        for (name, _) in files {
            windows::sidecar(&name, true)?;
        }
        #[cfg(unix)]
        for (name, info) in files {
            if let Err(error) = secure(&name, &info)
                && !matches!(error.downcast_ref::<std::io::Error>(), Some(e) if e.kind()==ErrorKind::NotFound)
            {
                return Err(error);
            }
        }
    }
    Ok(main.is_some())
}

pub(crate) fn canonical(path: &Path, create_parent: bool) -> Result<PathBuf> {
    let name = path
        .file_name()
        .context("expected ledger database filename")?;
    let absolute = std::path::absolute(path)?;
    let parent = absolute.parent().context("missing database parent")?;
    if inspect(parent, true)?.is_none() {
        ensure!(create_parent, "missing ledger directory");
        mkdir(parent, true)?;
    }
    let parent = parent.canonicalize()?;
    ensure!(
        parent.parent().is_some(),
        "ledger requires a private directory"
    );
    let db = parent.join(name);
    if inspect(&db, false)?.is_some() {
        // Resolve the *existing* filename too. A case-folding filesystem may
        // otherwise admit a second writer and miss the managed agent lock.
        let canonical = db.canonicalize()?;
        ensure!(
            canonical.parent() == Some(parent.as_path()),
            "ledger directory changed"
        );
        if !create_parent {
            ensure!(check_files(&canonical, false)?, "ledger does not exist");
        }
        Ok(canonical)
    } else {
        ensure!(create_parent, "ledger does not exist");
        Ok(db)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn receipt_publication_consumes_only_the_winning_candidate() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let receipt = dir.path().join("receipt");
        let temp = dir.path().join("pending");
        fs::write(&temp, b"first")?;
        publish_new(&temp, &receipt)?;
        assert!(!temp.try_exists()?);
        assert!(inspect(&receipt, false)?.is_some());

        // Another publisher won after the caller's absence check.
        fs::write(&temp, b"second")?;
        assert!(publish_new(&temp, &receipt).is_err());
        assert_eq!(fs::read(&receipt)?, b"first");
        assert_eq!(fs::read(&temp)?, b"second");
        Ok(())
    }
}
