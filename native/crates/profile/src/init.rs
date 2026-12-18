//! Create a new profile, never certify an existing tree. The last write
//! admits the complete layout. On failure preserve the unmarked directory.
use super::{Sandbox, canonical};
use anyhow::{Context, Result, ensure};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Component, Path, PathBuf},
};

pub(super) const MARKER: &str = ".codex-usage-profile";
const CHILDREN: &[&str] = &[
    ".codex",
    ".codex/sessions",
    ".codex/archived_sessions",
    "settings",
    "review",
    "exports",
    "bin",
];

pub(super) fn qualified(root: &Path) -> Result<PathBuf> {
    ensure!(
        root.is_absolute()
            && root
                .components()
                .all(|c| !matches!(c, Component::ParentDir))
            && root.file_name().is_some(),
        "absolute private profile path required"
    );
    let name = root.to_str().context("profile must be UTF-8")?;
    ensure!(
        !name.chars().any(char::is_control),
        "unexpected profile name"
    );
    let parent = root.parent().context("missing parent")?;
    ensure!(
        parent.parent().is_some() && canonical(parent)? == parent,
        "use the canonical parent directory"
    );
    ensure!(canonical(root)? == root, "unexpected profile alias");
    Ok(root.to_owned())
}

pub(super) fn content(root: &Path) -> Result<Vec<u8>> {
    let path = root.to_str().context("profile must be UTF-8")?;
    Ok(format!("codex-usage-standalone-v1\n{path}\n").into_bytes())
}

fn directory(path: &Path) -> Result<()> {
    let builder = fs::DirBuilder::new();
    #[cfg(unix)]
    let builder = {
        use std::os::unix::fs::DirBuilderExt;
        let mut private = builder;
        private.mode(0o700);
        private
    };
    builder.create(path)?;
    #[cfg(windows)]
    super::windows::secure(&super::windows::open_dir(path)?, true)?;
    Ok(())
}

pub fn initialize(root: &Path) -> Result<Sandbox> {
    ensure!(
        std::env::var_os(super::TEMP).is_none() && std::env::var_os(super::PROFILE).is_none(),
        "unset active profiles before initialization"
    );
    create(root)
}

fn create(root: &Path) -> Result<Sandbox> {
    let parent = root.parent().context("missing profile parent")?;
    ensure!(
        root.is_absolute() && parent.parent().is_some() && canonical(parent)? == parent,
        "select a new directory under a canonical, existing parent"
    );
    let name = root
        .file_name()
        .and_then(|n| n.to_str())
        .context("missing profile name")?;
    ensure!(
        !name.chars().any(char::is_control)
            && name != ".codex"
            && name != ".codex-usage"
            && root.components().all(|c| c != Component::ParentDir),
        "select a dedicated native profile name"
    );
    directory(root).context("profile must be a new directory")?;
    qualified(root)?;
    for sub in CHILDREN {
        directory(&root.join(sub))?;
    }
    let mut opts = OpenOptions::new();
    opts.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut marker = opts.open(root.join(MARKER))?;
    #[cfg(windows)]
    super::windows::secure(&marker, false)?;
    marker.write_all(&content(root)?)?;
    marker.sync_all()?;
    drop(marker);
    #[cfg(unix)]
    fs::File::open(root)?.sync_all()?;
    Sandbox::admit_profile(root)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_adoption_or_copy_rebinding() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let parent = canonical(temp.path())?;
        assert!(create(&parent).is_err());
        assert!(create(&parent.join(".codex")).is_err());
        let root = parent.join("personal");
        let profile = create(&root)?;
        assert!(profile.is_persistent());
        assert!(create(&root).is_err());
        profile.profile(&root.join(".codex"))?;
        assert!(profile.profile(&root.join("another")).is_err());
        assert!(profile.require(&profile.marker()).is_err());
        let second = parent.join("relocated");
        fs::rename(&root, &second)?;
        assert!(Sandbox::admit_profile(&second).is_err());
        assert!(profile.require(&root.join("exports")).is_err());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn reject_root_and_child_aliases_and_insecure_marker() -> Result<()> {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let temp = tempfile::tempdir()?;
        let parent = canonical(temp.path())?;
        let root = parent.join("personal");
        let p = create(&root)?;
        symlink(&root, parent.join("alias"))?;
        assert!(Sandbox::admit_profile(&parent.join("alias")).is_err());
        symlink(&parent, root.join("link"))?;
        assert!(p.require(&root.join("link/x")).is_err());
        fs::set_permissions(p.marker(), fs::Permissions::from_mode(0o644))?;
        assert!(p.require(&root.join("exports")).is_err());
        Ok(())
    }
}
