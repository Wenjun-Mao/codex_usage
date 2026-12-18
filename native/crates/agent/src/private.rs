use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
#[cfg(windows)]
use usage_profile::windows;

const MAX_PRIVATE_BYTES: u64 = 2 * 1024 * 1024;

pub fn canonical(path: &Path) -> Result<PathBuf> {
    #[cfg(windows)]
    return Ok(dunce::canonicalize(path)?);
    #[cfg(unix)]
    Ok(path.canonicalize()?)
}

pub fn alias(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes()
            & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
            != 0
    }
    #[cfg(unix)]
    meta.is_symlink()
}

fn safe(meta: &Metadata, directory: bool) -> Result<()> {
    ensure!(
        !alias(meta)
            && if directory {
                meta.is_dir()
            } else {
                meta.is_file()
            },
        "refusing aliased or unexpected collector state"
    );
    #[cfg(unix)]
    {
        // SAFETY: geteuid has no preconditions.
        ensure!(
            meta.uid() == unsafe { libc::geteuid() } && (directory || meta.nlink() == 1),
            "refusing foreign or multiply linked collector state"
        );
    }
    Ok(())
}

pub fn exists(path: &Path, directory: bool) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(m) => {
            safe(&m, directory)?;
            Ok(true)
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn secure(file: &File, directory: bool) -> Result<()> {
    let meta = file.metadata()?;
    safe(&meta, directory)?;
    #[cfg(unix)]
    {
        let mode = if directory { 0o700 } else { 0o600 };
        if meta.mode() & 0o7777 != mode {
            file.set_permissions(fs::Permissions::from_mode(mode))?;
        }
    }
    #[cfg(windows)]
    windows::secure(file, directory)?;
    Ok(())
}

fn options() -> OpenOptions {
    let mut opts = File::options();
    opts.read(true);
    #[cfg(unix)]
    opts.mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    opts
}

pub fn directory(path: &Path, managed: bool) -> Result<()> {
    let existing = exists(path, true)?;
    if !existing {
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        builder.mode(0o700);
        builder.recursive(true).create(path)?;
    }
    // Never chmod a pre-existing arbitrary --settings-file parent.
    if existing && !managed {
        #[cfg(unix)]
        ensure!(
            fs::symlink_metadata(path)?.mode() & 0o022 == 0,
            "unsafe shared settings directory"
        );
        return Ok(());
    }
    #[cfg(unix)]
    let dir = options()
        .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
        .open(path)?;
    #[cfg(windows)]
    let dir = windows::open_dir(path)?;
    secure(&dir, true)
}

pub fn protect_settings(path: &Path) -> Result<()> {
    if exists(path, false)? {
        secure(&options().open(path)?, false)?;
    }
    Ok(())
}

pub fn read(path: &Path) -> Result<Option<Vec<u8>>> {
    let parent = path.parent().context("missing settings parent")?;
    if !exists(parent, true)? || !exists(path, false)? {
        return Ok(None);
    }
    let file = options().open(path)?;
    safe(&file.metadata()?, false)?;
    let mut bytes = Vec::new();
    file.take(MAX_PRIVATE_BYTES + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_PRIVATE_BYTES,
        "private state exceeds size limit"
    );
    Ok(Some(bytes))
}

// The JSON file itself is replaced on save. Serialize selection changes on a
// stable sibling, not the old JSON inode. Never truncate or unlink that lock.
pub fn lock_settings(path: &Path) -> Result<File> {
    let dir = path.parent().context("missing settings directory")?;
    directory(dir, false)?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .context("invalid settings filename")?;
    let lock = dir.join(format!(".{name}.selection.lock"));
    exists(&lock, false)?;
    let file = options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock)?;
    safe(&file.metadata()?, false)?;
    #[cfg(windows)]
    windows::single(&file)?;
    fs2::FileExt::try_lock_exclusive(&file).context("collector settings are busy")?;
    Ok(file)
}

pub fn write(path: &Path, payload: &Value) -> Result<()> {
    publish(path, payload, true)
}

pub fn publish(path: &Path, payload: &Value, replace: bool) -> Result<()> {
    let dir = path.parent().context("missing private state parent")?;
    directory(dir, false)?;
    exists(path, false)?;
    let mut temp = tempfile::Builder::new()
        .prefix(".usage-")
        .tempfile_in(dir)?;
    secure(temp.as_file(), false)?;
    serde_json::to_writer_pretty(&mut temp, payload)?;
    temp.write_all(b"\n")?;
    ensure!(
        temp.as_file().metadata()?.len() <= MAX_PRIVATE_BYTES,
        "private state exceeds size limit"
    );
    temp.as_file().sync_all()?;
    if replace {
        temp.persist(path)?;
    } else {
        temp.persist_noclobber(path)?;
    }
    Ok(())
}
