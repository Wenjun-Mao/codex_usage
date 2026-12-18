//! Marker-bound standalone and test profiles. The marketplace agent has a
//! separate, narrower set of path checks; Sandbox never falls back to it.
mod init;
pub mod managed;
pub mod peers;
#[cfg(windows)]
pub mod windows;
pub use init::initialize;
pub const PROFILE: &str = "CODEX_USAGE_NATIVE_PROFILE";
pub const TEMP: &str = "CODEX_USAGE_NATIVE_SANDBOX";
use anyhow::{Context, Result, ensure};
use std::{
    env, fs,
    io::ErrorKind,
    path::{Component, Path, PathBuf},
};

const MARK: &str = ".codex-usage-sandbox";
const CONTENT: &[u8] = b"codex-usage-test-v1\n";

#[derive(Clone)]
pub struct Sandbox(PathBuf, bool);

impl Sandbox {
    pub fn load() -> Result<Self> {
        if let Some(profile) = Self::explicit()? {
            return Ok(profile);
        }
        let root = env::var_os(TEMP)
            .context("set CODEX_USAGE_NATIVE_PROFILE to an initialized profile or use CODEX_USAGE_NATIVE_SANDBOX")?;
        Self::open(Path::new(&root))
    }

    pub fn explicit() -> Result<Option<Self>> {
        let Some(root) = env::var_os(PROFILE) else {
            return Ok(None);
        };
        ensure!(env::var_os(TEMP).is_none(), "conflicting native profiles");
        Self::admit_profile(Path::new(&root)).map(Some)
    }

    fn admit_profile(root: &Path) -> Result<Self> {
        let profile = Self(init::qualified(root)?, true);
        profile.check()?;
        Ok(profile)
    }

    pub fn is_persistent(&self) -> bool {
        self.1
    }

    pub fn marker(&self) -> PathBuf {
        self.0.join(if self.1 { init::MARKER } else { MARK })
    }

    fn open(root: &Path) -> Result<Self> {
        ensure!(
            root.is_absolute() && root.parent().is_some(),
            "explicit absolute test root required"
        );
        let root = canonical(root)?;
        let temps = [
            env::temp_dir(),
            #[cfg(unix)]
            PathBuf::from("/tmp"),
            // A contained host may allow the canonical directory but not the symlink.
            #[cfg(target_os = "macos")]
            PathBuf::from("/private/tmp"),
        ];
        ensure!(
            temps
                .into_iter()
                .filter_map(|p| canonical(&p).ok())
                .any(|t| t != root && root.starts_with(t)),
            "expected disposable temporary root"
        );
        let s = Self(root, false);
        s.check()?;
        Ok(s)
    }

    fn check(&self) -> Result<()> {
        let dir = self.0.symlink_metadata()?;
        let marker = self.marker();
        let content = if self.1 {
            init::content(&self.0)?
        } else {
            CONTENT.to_vec()
        };
        let m = marker.symlink_metadata()?;
        ensure!(
            dir.is_dir() && m.is_file() && m.len() == content.len() as u64,
            "invalid sandbox marker"
        );
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            ensure!(
                (dir.file_attributes() | m.file_attributes()) & 0x400 == 0,
                "unexpected reparse point"
            );
            windows::single(&fs::File::open(&marker)?)?;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            // SAFETY: no arguments or memory transfer.
            let uid = unsafe { libc::geteuid() };
            ensure!(
                m.uid() == uid
                    && dir.uid() == uid
                    && m.nlink() == 1
                    && (m.mode() | dir.mode()) & 0o077 == 0,
                "sandbox directory and marker must be private"
            );
        }
        ensure!(fs::read(marker)? == content, "wrong sandbox marker");
        Ok(())
    }

    pub fn root(&self) -> &Path {
        &self.0
    }

    /// Resolve existing ancestors one component at a time, including in
    /// front of files that have not been created yet.
    pub fn require(&self, path: &Path) -> Result<()> {
        self.check()?;
        // A short Windows profile uses an ordinary drive prefix. Accept the
        // same safe local spelling emitted by std::fs::canonicalize, without
        // resolving untrusted descendants or normalizing traversal.
        #[cfg(windows)]
        let path = if !path.starts_with(&self.0) {
            dunce::simplified(path)
        } else {
            path
        };
        let mut here = self.0.clone();
        ensure!(
            path.is_absolute() && path != self.0,
            "expected a sandbox child"
        );
        let tail = path
            .strip_prefix(&self.0)
            .context("path outside test root")?;
        for component in tail.components() {
            ensure!(
                matches!(component, Component::Normal(_)),
                "unsafe test path"
            );
            here.push(component);
            match here.symlink_metadata() {
                Ok(meta) => {
                    ensure!(
                        !meta.is_symlink() && (meta.is_dir() || meta.is_file()),
                        "unsafe path alias"
                    );
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::MetadataExt;
                        ensure!(meta.is_dir() || meta.nlink() == 1, "refusing linked file");
                    }
                    #[cfg(windows)]
                    {
                        use std::os::windows::fs::MetadataExt;
                        ensure!(
                            meta.file_attributes() & 0x400 == 0,
                            "refusing reparse point"
                        );
                        if meta.is_file() {
                            windows::regular(&here)?;
                        }
                    }
                }
                Err(e) if e.kind() == ErrorKind::NotFound => (),
                Err(e) => return Err(e.into()),
            }
        }
        ensure!(here != self.marker(), "marker is not a data file");
        Ok(())
    }

    pub fn profile(&self, home: &Path) -> Result<()> {
        if self.is_persistent() {
            ensure!(
                home == self.root().join(".codex"),
                "home must belong to this native profile"
            );
        }
        self.require(home)?;
        for dir in ["sessions", "archived_sessions", ".codex-usage"] {
            self.require(&home.join(dir))?;
        }
        Ok(())
    }

    /// An absent executable means quota is explicitly unavailable, never a search
    /// of the user's PATH or installed applications.
    pub fn probe(&self) -> Result<Option<PathBuf>> {
        let Some(raw) = env::var_os("CODEX_CLI_PATH").filter(|s| !s.is_empty()) else {
            return Ok(None);
        };
        let path = PathBuf::from(raw);
        self.require(&path)?;
        if self.1 {
            ensure!(
                path.parent() == Some(self.0.join("bin").as_path()) && path.is_file(),
                "set CODEX_CLI_PATH to an explicit executable in the private bin directory"
            );
        }
        Ok(Some(path))
    }
}

/// Normalize an existing filesystem path to the same spelling as profile roots.
/// This is not an admission check; call `require` before accessing a file.
pub fn canonical(path: &Path) -> Result<PathBuf> {
    #[cfg(windows)]
    return Ok(dunce::canonicalize(path)?);
    #[cfg(not(windows))]
    Ok(path.canonicalize()?)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};
    #[test]
    fn private_opt_in_does_not_admit_traversal_or_indirection() -> Result<()> {
        let t = tempfile::tempdir()?;
        let root = t.path().canonicalize()?;
        assert!(Sandbox::open(&root).is_err());
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700))?;
        let marker = root.join(MARK);
        fs::write(&marker, CONTENT)?;
        fs::set_permissions(&marker, fs::Permissions::from_mode(0o600))?;
        let s = Sandbox::open(&root)?;
        s.require(&root.join("new/config"))?;
        assert!(s.require(&root.join("new/../config")).is_err());
        assert!(s.require(&root).is_err());
        assert!(s.require(&marker).is_err());
        assert!(s.require(root.parent().unwrap()).is_err());
        symlink(root.parent().unwrap(), root.join("alias"))?;
        assert!(s.require(&root.join("alias/new/file")).is_err());
        fs::write(marker, b"")?;
        assert!(s.require(&root.join("new")).is_err());
        Ok(())
    }
}
