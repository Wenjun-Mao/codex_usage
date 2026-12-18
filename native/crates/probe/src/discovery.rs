//! Production discovery only. A broken override never changes account context.
//! Do not ask CreateProcess or execvp to search the current working directory.
use std::{
    env,
    ffi::{OsStr, OsString},
    path::{Component, Path, PathBuf},
};

fn executable(path: &Path) -> Option<OsString> {
    if !path.is_absolute() || path.components().any(|c| c == Component::ParentDir) {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // Resolve installed symlinks (e.g. package managers), then run only a
        // regular executable owned by this account or the system.
        let real = path.canonicalize().ok()?;
        let info = real.symlink_metadata().ok()?;
        // SAFETY: geteuid has no preconditions.
        let uid = unsafe { libc::geteuid() };
        if !info.is_file()
            || (info.uid() != uid && info.uid() != 0)
            || info.mode() & 0o111 == 0
            || info.mode() & 0o022 != 0
        {
            return None;
        }
        Some(real.into_os_string())
    }
    #[cfg(windows)]
    {
        let path = usage_profile::managed::local(path).ok()?;
        let real = usage_profile::canonical(&path).ok()?;
        let real = usage_profile::managed::local(&real).ok()?;
        let ext = real.extension()?.to_str()?;
        if !["exe", "cmd", "bat", "com"]
            .iter()
            .any(|x| ext.eq_ignore_ascii_case(x))
        {
            return None;
        }
        usage_profile::windows::regular(&real).ok()?;
        Some(real.into_os_string())
    }
}

fn in_path(path: &OsStr) -> Option<OsString> {
    #[cfg(windows)]
    let names = ["codex.exe", "codex.cmd", "codex.bat", "codex.com"];
    #[cfg(unix)]
    let names = ["codex"];
    env::split_paths(path)
        .filter(|dir| dir.is_absolute())
        .find_map(|dir| names.iter().find_map(|name| executable(&dir.join(name))))
}

fn installed() -> Vec<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let mut result = Vec::new();
        let user = env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute());
        for layout in [
            "Contents/Resources/codex-cli/CodexCLI.app/Contents/MacOS/codex",
            "Contents/Resources/codex",
        ] {
            for root in std::iter::once(PathBuf::from("/Applications"))
                .chain(user.as_ref().map(|h| h.join("Applications")))
            {
                result.push(root.join("ChatGPT.app").join(layout));
            }
        }
        result
    }
    #[cfg(windows)]
    {
        let mut result = Vec::new();
        if let Some(local) = env::var_os("LOCALAPPDATA")
            .and_then(|p| usage_profile::managed::local(Path::new(&p)).ok())
        {
            for folder in [
                "OpenAI/Codex/bin",
                "Packages/OpenAI.Codex_2p2nqsd0c76g0/LocalCache/Local/OpenAI/Codex/bin",
            ] {
                let root = local.join(folder);
                result.push(root.join("codex.exe"));
                if let Ok(entries) = root.read_dir() {
                    result.extend(entries.flatten().map(|item| item.path().join("codex.exe")));
                }
            }
        }
        result
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    Vec::new()
}

fn select(
    override_path: Option<OsString>,
    apps: impl FnOnce() -> Vec<PathBuf>,
    path: Option<OsString>,
) -> Vec<OsString> {
    if let Some(value) = override_path {
        let raw = value
            .to_str()
            .map(|s| OsStr::new(s.trim()))
            .unwrap_or(&value);
        if !raw.is_empty() {
            return executable(Path::new(raw)).into_iter().collect();
        }
    }
    let mut seen = Vec::new();
    for exe in apps()
        .iter()
        .filter_map(|p| executable(p))
        .chain(path.as_deref().and_then(in_path))
    {
        if !seen.contains(&exe) {
            seen.push(exe);
        }
    }
    seen
}

pub(crate) fn candidates() -> Vec<OsString> {
    select(
        env::var_os("CODEX_CLI_PATH"),
        installed,
        env::var_os("PATH"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn only_absolute_executables_and_no_fallback_from_override() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        #[cfg(windows)]
        let root = usage_profile::canonical(temp.path())?;
        #[cfg(unix)]
        let root = temp.path().canonicalize()?;
        let named = if cfg!(windows) { "codex.exe" } else { "codex" };
        let app = root.join("app").join(named);
        let cli = root.join("bin").join(named);
        for file in [&app, &cli] {
            fs::create_dir(file.parent().unwrap())?;
            fs::write(file, [])?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(file, fs::Permissions::from_mode(0o700))?;
            }
        }
        let path = || Some(env::join_paths([Path::new("."), cli.parent().unwrap()]).unwrap());
        let never = || panic!("unexpected automatic discovery");
        for bad in [PathBuf::from(named), root.join("missing"), root.join("bin")] {
            assert!(select(Some(bad.into_os_string()), never, path()).is_empty());
        }
        assert_eq!(
            select(Some(app.clone().into_os_string()), never, path()),
            [app.as_os_str()]
        );
        assert_eq!(
            select(None, || vec![app.clone(), app.clone()], path()),
            [app.as_os_str(), cli.as_os_str()]
        );
        assert!(select(None, Vec::new, Some(OsString::from("."))).is_empty());
        #[cfg(unix)]
        {
            use std::os::unix::fs::{PermissionsExt, symlink};
            let alias = root.join("alias");
            symlink(&cli, &alias)?;
            assert_eq!(executable(&alias).as_deref(), Some(cli.as_os_str()));
            fs::set_permissions(&cli, fs::Permissions::from_mode(0o777))?;
            assert!(executable(&alias).is_none());
        }
        Ok(())
    }
}
