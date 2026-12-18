//! Filesystem policy for the release agent. A selected settings file and
//! CODEX_HOME are independent grants, not permission to use a common ancestor.
use super::{MARK, canonical, init};
use anyhow::{Context, Result, ensure};
use std::{
    env, fs,
    io::ErrorKind,
    path::{Component, Path, PathBuf},
};

/// Handle system spellings without projecting an arbitrary link through a
/// missing descendant. Check traversal before Windows can normalize it away.
pub fn local(path: &Path) -> Result<PathBuf> {
    ensure!(
        path.is_absolute()
            && path.file_name().is_some()
            && path
                .to_str()
                .is_some_and(|s| !s.chars().any(char::is_control))
            && !path.components().any(|c| c == Component::ParentDir),
        "expected an absolute local collector path without traversal"
    );
    #[cfg(windows)]
    {
        use std::path::Prefix;
        ensure!(
            matches!(path.components().next(), Some(Component::Prefix(p))
                if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))),
            "expected a local drive"
        );
        for part in path.components() {
            if let Component::Normal(name) = part {
                let s = name.to_str().context("invalid collector path")?;
                ensure!(
                    !s.contains(':') && !s.ends_with([' ', '.']),
                    "unsafe Windows path"
                );
            }
        }
        return Ok(dunce::simplified(path).to_owned());
    }
    #[cfg(target_os = "macos")]
    for alias in ["/tmp", "/var"] {
        if let Ok(tail) = path.strip_prefix(alias) {
            let actual = Path::new("/private").join(&alias[1..]);
            ensure!(
                canonical(Path::new(alias))? == actual,
                "unexpected system alias"
            );
            return Ok(actual.join(tail));
        }
    }
    #[cfg(not(windows))]
    Ok(path.to_owned())
}

fn metadata(path: &Path) -> Result<Option<fs::Metadata>> {
    match path.symlink_metadata() {
        Ok(m) => {
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                ensure!(m.file_attributes() & 0x400 == 0, "unexpected reparse point");
            }
            ensure!(!m.is_symlink(), "unexpected collector path alias");
            Ok(Some(m))
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn owned(_meta: &fs::Metadata) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid has no preconditions.
        ensure!(
            _meta.uid() == unsafe { libc::geteuid() } && _meta.mode() & 0o022 == 0,
            "refusing shared or foreign collector path"
        );
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct DirectoryId(u64, u64);

fn identity(path: &Path) -> Result<DirectoryId> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = metadata(path)?.context("collector directory disappeared")?;
        ensure!(m.is_dir(), "collector directory changed");
        Ok(DirectoryId(m.dev(), m.ino()))
    }
    #[cfg(windows)]
    {
        let (volume, id) = super::windows::directory_id(path)?;
        Ok(DirectoryId(volume, id))
    }
}

// Check each ancestor before looking through it. Never adopt an isolated
// profile just because its selector was omitted (including a broken marker).
fn directory(path: &Path, creating: bool) -> Result<bool> {
    ensure!(local(path)? == path, "expected a normalized collector path");
    let mut nearest = None;
    for dir in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
        let Some(m) = metadata(dir)? else {
            if creating {
                owned(&nearest.context("no private parent directory")?)?;
            }
            return Ok(false);
        };
        ensure!(m.is_dir(), "expected collector directory");
        for marker in [MARK, init::MARKER] {
            ensure!(
                metadata(&dir.join(marker))?.is_none(),
                "use the explicit native profile selector"
            );
        }
        nearest = Some(m);
    }
    owned(&nearest.context("missing collector directory")?)?;
    Ok(true)
}

fn regular(path: &Path) -> Result<()> {
    if let Some(m) = metadata(path)? {
        ensure!(m.is_file(), "expected regular collector file");
        owned(&m)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            ensure!(m.nlink() == 1, "refusing linked collector file");
        }
        #[cfg(windows)]
        super::windows::regular(path)?;
    }
    Ok(())
}

fn reserved(path: &Path) -> bool {
    path.components().any(|part| {
        [
            MARK,
            init::MARKER,
            ".codex-usage",
            ".codex-usage-cache",
            "sessions",
            "archived_sessions",
        ]
        .iter()
        .any(|name| part.as_os_str().eq_ignore_ascii_case(name))
    })
}

pub fn settings(path: &Path) -> Result<()> {
    let dir = path.parent().context("missing settings parent")?;
    let in_state =
        path.ends_with(".codex-usage/settings.json") && dir.parent().is_some_and(|p| !reserved(p));
    ensure!(
        local(path)? == path
            && (!reserved(path) || in_state)
            && path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("json")),
        "expected a dedicated settings JSON file"
    );
    directory(dir, true)?;
    regular(path)
}

pub fn home(path: &Path, settings: &Path) -> Result<Option<DirectoryId>> {
    ensure!(!reserved(path), "invalid Codex home");
    ensure!(
        (!settings.starts_with(path) && !reserved(settings))
            || settings == path.join(".codex-usage/settings.json"),
        "keep settings separate from Codex inputs"
    );
    if !directory(path, false)? {
        return Ok(None);
    }
    for child in ["sessions", "archived_sessions", ".codex-usage"] {
        if let Some(m) = metadata(&path.join(child))? {
            ensure!(m.is_dir(), "invalid Codex home directory");
            owned(&m)?;
        }
    }
    Ok(Some(identity(path)?))
}

pub fn audit(path: &Path, settings: &Path, home: &Path) -> Result<()> {
    ensure!(
        path.parent() == settings.parent()
            && !path.as_os_str().eq_ignore_ascii_case(settings.as_os_str())
            && !path.starts_with(home)
            && !reserved(path),
        "audit must be beside settings and outside Codex home"
    );
    self::settings(path)?;
    ensure!(
        path.parent().is_some_and(Path::is_dir),
        "missing audit directory"
    );
    Ok(())
}

pub fn user_root() -> Result<PathBuf> {
    let key = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let root = local(Path::new(
        &env::var_os(key).context("missing user profile")?,
    ))?;
    ensure!(directory(&root, false)?, "missing user directory");
    ensure!(canonical(&root)? == root, "unexpected user directory alias");
    Ok(root)
}

#[cfg(target_os = "macos")]
pub fn launch_agents() -> Result<PathBuf> {
    let path = user_root()?.join("Library/LaunchAgents");
    directory(&path, false)?;
    Ok(path)
}

/// Only the selected account may contribute checkout evidence. Never widen
/// to a common drive, temporary directory or a custom home's parent.
pub fn project_root(home: &Path) -> PathBuf {
    user_root()
        .ok()
        .filter(|root| home.starts_with(root))
        .unwrap_or_else(|| home.to_owned())
}

pub fn import_root(home: &Path) -> Result<PathBuf> {
    let root = user_root()?;
    ensure!(
        home != root && home.starts_with(&root),
        "legacy import requires a Codex home inside the user profile"
    );
    if let Some(raw) = env::var_os("CODEX_USAGE_LEGACY_CACHE_PATHS") {
        for path in env::split_paths(&raw).filter(|p| !p.as_os_str().is_empty()) {
            ensure!(
                local(&path)? == path && path.starts_with(home.join(".codex-usage-cache")),
                "legacy override must be inside the selected Codex cache"
            );
        }
    }
    Ok(root)
}
