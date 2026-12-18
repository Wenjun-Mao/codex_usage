//! Only named paths in the caller's disposable sandbox. Cache rows are not
//! authority to follow links, consult a checkout, or open an arbitrary path.
use anyhow::{Context, Result, ensure};
use std::{
    fs::{File, Metadata},
    io::ErrorKind,
    path::{Component, Path, PathBuf},
};

// The profile may use an ordinary drive path, while std canonicalizes it
// to VerbatimDisk. Accept only that prefix change, never a different root.
pub(super) fn canonical_root(root: &Path) -> Result<PathBuf> {
    ensure!(
        root.is_absolute() && root.parent().is_some(),
        "canonical sandbox required"
    );
    let canonical = root.canonicalize()?;
    #[cfg(windows)]
    {
        use std::path::Prefix;
        let mut supplied = root.components();
        let mut resolved = canonical.components();
        if let (Some(Component::Prefix(a)), Some(Component::Prefix(b))) =
            (supplied.next(), resolved.next())
            && matches!((a.kind(), b.kind()), (Prefix::Disk(x), Prefix::VerbatimDisk(y)) if x == y)
            && supplied.eq(resolved)
        {
            return Ok(canonical);
        }
    }
    ensure!(canonical == root, "canonical sandbox required");
    Ok(canonical)
}

pub fn ledger(root: &Path, home: &Path) -> Result<PathBuf> {
    canonical_root(root)?;
    // The plan exposes this spelling as an exact precedence choice.
    let path = home.join(".codex-usage").join("usage-ledger.sqlite3");
    inspect(root, home, true)?;
    inspect(root, &path, false)?;
    Ok(path)
}

pub fn inspect(root: &Path, path: &Path, directory: bool) -> Result<Option<Metadata>> {
    let tail = path
        .strip_prefix(root)
        .context("path outside migration sandbox")?;
    ensure!(
        !tail.as_os_str().is_empty() && tail != Path::new(".codex-usage-sandbox"),
        "invalid migration path"
    );
    let mut here = root.to_owned();
    let mut found = None;
    for part in tail.components() {
        let Component::Normal(name) = part else {
            anyhow::bail!("unsafe migration path")
        };
        #[cfg(windows)]
        ensure!(
            !name.to_string_lossy().contains(':'),
            "alternate stream not admitted"
        );
        here.push(name);
        let info = match here.symlink_metadata() {
            Ok(m) => m,
            Err(e) if e.kind() == ErrorKind::NotFound => {
                found = None;
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        let dir = directory || here != path;
        ensure!(
            if dir { info.is_dir() } else { info.is_file() },
            "expected unlinked migration path"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            ensure!(dir || info.nlink() == 1, "hard link refused");
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            ensure!(info.file_attributes() & 0x400 == 0, "reparse point refused");
            if !dir {
                open(&here)?;
            }
        }
        found = Some(info);
    }
    Ok(found)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Identity {
    pub device: u64,
    pub inode: u64,
}

#[cfg(unix)]
fn identity(file: &File) -> Result<Identity> {
    use std::os::unix::fs::MetadataExt;
    let m = file.metadata()?;
    ensure!(m.is_file() && m.nlink() == 1, "unsafe migration input");
    Ok(Identity {
        device: m.dev(),
        inode: m.ino(),
    })
}

// Traverse relative to directory descriptors so an ancestor swap cannot
// redirect a cache- or checkpoint-controlled read.
#[cfg(unix)]
pub fn read(root: &Path, path: &Path) -> Result<(File, Identity)> {
    use std::{
        ffi::CString,
        os::{
            fd::{AsRawFd, FromRawFd},
            unix::ffi::OsStrExt,
        },
    };
    inspect(root, path, false)?.context("migration input missing")?;
    let mut file = File::open(root)?;
    let mut parts = path.strip_prefix(root)?.components().peekable();
    while let Some(part) = parts.next() {
        let name = CString::new(part.as_os_str().as_bytes())?;
        let mut flags = libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_RDONLY | libc::O_NONBLOCK;
        if parts.peek().is_some() {
            flags |= libc::O_DIRECTORY;
        }
        // SAFETY: live directory fd and NUL-terminated component, no creation.
        let fd = unsafe { libc::openat(file.as_raw_fd(), name.as_ptr(), flags) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        // SAFETY: openat returned a new owned file descriptor.
        file = unsafe { File::from_raw_fd(fd) };
    }
    let id = identity(&file)?;
    Ok((file, id))
}

#[cfg(windows)]
fn open(path: &Path) -> Result<(File, Identity)> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::*;
    let file = File::options()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let mut info = std::mem::MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::uninit();
    // SAFETY: the file remains live; the struct is only read on success.
    let info = unsafe {
        ensure!(
            GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) != 0,
            "cannot verify input"
        );
        info.assume_init()
    };
    ensure!(
        info.nNumberOfLinks == 1
            && info.dwFileAttributes & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY)
                == 0,
        "unsafe migration input"
    );
    let (device, inode) = usage_profile::windows::file_id(&file)?;
    Ok((file, Identity { device, inode }))
}

#[cfg(windows)]
pub fn read(root: &Path, path: &Path) -> Result<(File, Identity)> {
    inspect(root, path, false)?.context("migration input missing")?;
    open(path)
}
