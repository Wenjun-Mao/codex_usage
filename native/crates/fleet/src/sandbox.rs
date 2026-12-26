//! Offline inputs are quiescent; copy them before opening SQLite. Private
//! dashboard snapshots may have readers, so they use SQLite online backup.
mod snapshot;
use anyhow::{Context, Result, ensure};
use std::{
    ffi::CString,
    fs::{self, File, Metadata, OpenOptions},
    io::{self, ErrorKind},
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Component, Path, PathBuf},
};
use tempfile::TempDir;

pub(crate) struct Sandbox {
    root: PathBuf,
    private: Option<PrivateStage>,
}

struct PrivateStage {
    state_id: (u64, u64),
    path: PathBuf,
    stage_id: (u64, u64),
}

fn directory_id(path: &Path) -> Result<(u64, u64)> {
    let meta = inspect(path, true)?;
    Ok((meta.dev(), meta.ino()))
}

fn generation(state: &Path, path: &Path, prefix: &str) -> Result<()> {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .context("missing generation")?;
    // Compare OS strings: Path equality ignores "." and repeated separators.
    ensure!(
        name.strip_prefix(prefix).is_some_and(|id| {
            id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        }) && path.as_os_str() == state.join(name).as_os_str(),
        "invalid generation"
    );
    Ok(())
}

fn absolute(path: &Path) -> Result<PathBuf> {
    ensure!(
        path.is_absolute() && !path.components().any(|c| matches!(c, Component::ParentDir)),
        "invalid path"
    );
    // Darwin's system aliases are the only non-canonical prefixes allowed.
    #[cfg(target_os = "macos")]
    for alias in ["/tmp", "/var"] {
        if let Ok(rest) = path.strip_prefix(alias) {
            return Ok(Path::new("/private").join(&alias[1..]).join(rest));
        }
    }
    Ok(path.to_owned())
}

fn inspect(path: &Path, directory: bool) -> Result<Metadata> {
    let meta = path.symlink_metadata()?;
    ensure!(
        if directory {
            meta.is_dir()
        } else {
            meta.is_file() && meta.nlink() == 1
        },
        "unsafe file type"
    );
    // SAFETY: no parameters or preconditions.
    ensure!(
        meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o022 == 0,
        "unsafe owner or permissions"
    );
    Ok(meta)
}

fn stamp(m: &Metadata) -> [i128; 6] {
    [
        m.dev() as _,
        m.ino() as _,
        m.len() as _,
        m.mtime() as _,
        m.ctime() as _,
        (m.mtime_nsec() as i128) << 64 | m.ctime_nsec() as i128,
    ]
}

impl Sandbox {
    fn offline(root: PathBuf) -> Self {
        Self {
            root,
            private: None,
        }
    }

    pub(crate) fn get() -> Result<Self> {
        if let Some(profile) = usage_profile::Sandbox::explicit()? {
            return Ok(Self::offline(profile.root().to_owned()));
        }
        let root = absolute(Path::new(
            &std::env::var_os("CODEX_USAGE_NATIVE_SANDBOX").context("sandbox required")?,
        ))?;
        #[cfg(target_os = "linux")]
        let bases = [PathBuf::from("/tmp"), PathBuf::from("/var/tmp")];
        #[cfg(target_os = "macos")]
        let bases = {
            let mut bases = vec![
                PathBuf::from("/private/tmp"),
                PathBuf::from("/private/var/tmp"),
            ];
            if let Ok(tmp) = absolute(&std::env::temp_dir())
                && tmp.starts_with("/private/var/folders")
                && tmp.ends_with("T")
            {
                bases.push(tmp);
            }
            bases
        };
        let base = bases
            .iter()
            .find(|p| root.starts_with(p))
            .context("not a temporary root")?;
        ensure!(
            root != *base && !bases.contains(&root),
            "sandbox must be a disposable subdirectory"
        );
        for part in root
            .ancestors()
            .filter(|p| !p.as_os_str().is_empty())
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
        {
            ensure!(part.symlink_metadata()?.is_dir(), "unsafe root");
        }
        ensure!(
            inspect(&root, true)?.mode() & 0o077 == 0,
            "private root required"
        );
        Ok(Self::offline(root))
    }

    /// The host pins state independently of the caller's stage arguments.
    /// Never infer this authority from a path supplied to the offline command.
    pub(crate) fn private(state: &Path, stage: &Path, mac: Option<&Path>) -> Result<Self> {
        ensure!(
            state.is_absolute()
                && state.parent().is_some()
                && state.canonicalize()?.as_os_str() == state.as_os_str()
                && inspect(state, true)?.mode() & 0o7777 == 0o700,
            "expected private canonical state"
        );
        generation(state, stage, "fleet-")?;
        let guard = Self {
            root: state.to_owned(),
            private: Some(PrivateStage {
                state_id: directory_id(state)?,
                path: stage.to_owned(),
                stage_id: directory_id(stage)?,
            }),
        };
        if let Some(source) = mac {
            let snapshot = source.ancestors().nth(2).context("missing snapshot")?;
            generation(state, snapshot, "snapshot-")?;
            ensure!(
                source.as_os_str() == snapshot.join(crate::LEDGER).as_os_str(),
                "invalid snapshot database"
            );
        }
        Ok(guard)
    }

    pub(crate) fn is_private(&self) -> bool {
        self.private.is_some()
    }

    pub(crate) fn default_db(&self) -> PathBuf {
        self.root.join(".codex").join(crate::LEDGER)
    }

    pub(crate) fn dir(&self, path: &Path) -> Result<PathBuf> {
        let path = absolute(path)?;
        let mut current = self.root.clone();
        let meta = inspect(&current, true)?;
        if let Some(pin) = &self.private {
            ensure!(
                meta.mode() & 0o7777 == 0o700
                    && (meta.dev(), meta.ino()) == pin.state_id
                    && directory_id(&pin.path)? == pin.stage_id,
                "private stage changed"
            );
        }
        for part in path.strip_prefix(&self.root)?.components() {
            current.push(part);
            inspect(&current, true)?;
        }
        ensure!(current.canonicalize()? == current, "noncanonical directory");
        Ok(current)
    }

    pub(crate) fn work(&self, parent: &Path) -> Result<TempDir> {
        let temp = tempfile::Builder::new()
            .prefix(".fleet-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(self.dir(parent)?)?;
        self.dir(temp.path())?;
        Ok(temp)
    }

    pub(crate) fn scratch(&self) -> Result<TempDir> {
        self.work(&self.root)
    }

    fn file(&self, path: &Path) -> Result<PathBuf> {
        let parent = self.dir(path.parent().context("missing parent")?)?;
        Ok(parent.join(path.file_name().context("missing name")?))
    }

    pub(crate) fn read<T>(&self, path: &Path, f: impl FnOnce(File) -> Result<T>) -> Result<T> {
        let path = self.file(path)?;
        let before = stamp(&inspect(&path, false)?);
        if self.is_private() {
            ensure!(
                path.canonicalize()?.as_os_str() == path.as_os_str(),
                "noncanonical input"
            );
        }
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&path)?;
        ensure!(before == stamp(&file.metadata()?), "input replaced");
        let value = f(file)?;
        ensure!(
            before == stamp(&inspect(&self.file(&path)?, false)?),
            "input changed"
        );
        Ok(value)
    }

    pub(crate) fn copy_db(
        &self,
        source: &Path,
        temp: &TempDir,
    ) -> Result<usage_ledger::FleetDraft> {
        let source = self.file(source)?;
        let sidecar = |path: &Path, suffix: &str| {
            let mut name = path.as_os_str().to_owned();
            name.push(suffix);
            PathBuf::from(name)
        };
        let state = || -> Result<_> {
            let mut stamps = Vec::new();
            for suffix in ["", "-wal", "-shm", "-journal"] {
                let path = sidecar(&source, suffix);
                match path.symlink_metadata() {
                    Err(e) if !suffix.is_empty() && e.kind() == ErrorKind::NotFound => {
                        stamps.push(None)
                    }
                    result => {
                        result?;
                        let meta = inspect(&path, false)?;
                        ensure!(!suffix.is_empty() || meta.len() >= 100, "empty database");
                        ensure!(
                            suffix != "-journal" || meta.len() == 0,
                            "unsealed rollback journal"
                        );
                        stamps.push(Some(stamp(&meta)));
                    }
                }
            }
            Ok(stamps)
        };
        let before = state()?;
        let dest =
            usage_ledger::FleetDraft::copy(temp.path(), before[1].is_some(), |suffix, out| {
                self.read(&sidecar(&source, suffix), |mut input| {
                    io::copy(&mut input, out)?;
                    Ok(())
                })
            })?;
        ensure!(state()? == before, "database changed during offline copy");
        Ok(dest)
    }

    pub(crate) fn publish(&self, temp: TempDir, stage: &Path, name: &str) -> Result<()> {
        let parent = self.dir(stage)?;
        let src = self.dir(temp.path())?;
        ensure!(
            src.parent() == Some(parent.as_path()),
            "staging directory changed"
        );
        File::open(src.join(crate::LEDGER))?.sync_all()?;
        File::open(src.join(".codex-usage"))?.sync_all()?;
        File::open(&src)?.sync_all()?;
        let old = CString::new(src.as_os_str().as_bytes())?;
        let new = CString::new(parent.join(name).as_os_str().as_bytes())?;
        // SAFETY: both C strings live until the exclusive rename returns.
        #[cfg(target_os = "macos")]
        let rc = unsafe { libc::renamex_np(old.as_ptr(), new.as_ptr(), libc::RENAME_EXCL) };
        // Avoid a glibc 2.28 symbol dependency. Older kernels/filesystems must
        // fail closed; plain rename could replace an existing empty directory.
        #[cfg(target_os = "linux")]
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
            return Err(io::Error::last_os_error().into());
        }
        let _ = temp.keep();
        File::open(parent)?.sync_all()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publication_never_replaces_an_empty_directory() -> Result<()> {
        let root = tempfile::tempdir()?;
        let stage = root.path().canonicalize()?;
        let sandbox = Sandbox::offline(stage.clone());
        let candidate = || -> Result<TempDir> {
            let temp = sandbox.work(&stage)?;
            let db = temp.path().join(crate::LEDGER);
            fs::create_dir(db.parent().unwrap())?;
            fs::write(db, b"synthetic")?;
            Ok(temp)
        };
        let dest = stage.join("result");
        fs::create_dir(&dest)?;
        let original = dest.metadata()?.ino();
        let error = sandbox.publish(candidate()?, &stage, "result").unwrap_err();
        assert_eq!(
            error.downcast_ref::<io::Error>().unwrap().kind(),
            ErrorKind::AlreadyExists
        );
        assert_eq!(original, dest.metadata()?.ino());
        fs::remove_dir(&dest)?;
        sandbox.publish(candidate()?, &stage, "result")?;
        assert_eq!(fs::read(dest.join(crate::LEDGER))?, b"synthetic");
        Ok(())
    }
}
