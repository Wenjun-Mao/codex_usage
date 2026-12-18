//! Rollouts are data, not filesystem authority. In the isolated build only
//! checkouts inside the caller's owned home can contribute live evidence.
use super::normalize;
use std::{
    fs::{self, Metadata},
    io::Read,
    path::{Component, Path, PathBuf},
};

pub struct Checkout {
    pub origin: String,
    common: PathBuf,
    git: PathBuf,
    home: PathBuf,
}

fn admissible(m: &Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if m.is_file() && m.nlink() != 1 {
            return false;
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    m.is_file() || m.is_dir()
}

pub(crate) fn checked(home: &Path, candidate: &Path) -> Option<PathBuf> {
    // An OS temp root can be /var/... to the caller but /private/var/...
    // to the rollout. Only resolve the supplied root, never a rollout path.
    let canonical;
    let tail = match candidate.strip_prefix(home) {
        Ok(tail) => tail,
        Err(_) => {
            canonical = dunce::canonicalize(home).ok()?;
            canonical.parent()?;
            candidate.strip_prefix(&canonical).ok()?
        }
    };
    if !home.is_absolute() || !home.symlink_metadata().ok()?.is_dir() {
        return None;
    }
    let mut path = home.to_path_buf();
    for part in tail.components() {
        match part {
            Component::Normal(name) => path.push(name),
            Component::CurDir => continue,
            Component::ParentDir if path != home => {
                path.pop();
            }
            _ => return None,
        }
        if !admissible(&path.symlink_metadata().ok()?) {
            return None;
        }
    }
    Some(path)
}

fn read(home: &Path, candidate: &Path) -> Option<String> {
    const LIMIT: u64 = 128 * 1024;
    let path = checked(home, candidate)?;
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > LIMIT {
        return None;
    }
    let file = fs::File::open(path).ok()?;
    let mut value = String::new();
    file.take(LIMIT + 1).read_to_string(&mut value).ok()?;
    (value.len() <= LIMIT as usize).then_some(value)
}

impl Checkout {
    // Do not spawn git on the authority of a rollout. A directly witnessed
    // HEAD proves ancestry; otherwise retain the original recorded remote.
    pub fn contains(&self, commit: &str) -> bool {
        let head = read(&self.home, &self.git.join("HEAD"));
        let Some(head) = head.as_deref().map(str::trim) else {
            return false;
        };
        let value = if let Some(name) = head.strip_prefix("ref: refs/heads/") {
            if name.is_empty()
                || !name
                    .split('/')
                    .all(|s| !matches!(s, "" | "." | "..") && !s.contains(['\\', ':']))
            {
                return false;
            }
            read(&self.home, &self.common.join("refs/heads").join(name))
        } else {
            Some(head.to_owned())
        };
        matches!(commit.len(), 40 | 64)
            && commit.bytes().all(|x| x.is_ascii_hexdigit())
            && value.is_some_and(|s| s.trim().eq_ignore_ascii_case(commit))
    }
}

fn origin(home: &Path, path: &Path) -> Option<String> {
    let config = read(home, &path.join("config"))?;
    let mut remote = false;
    let mut value = None;
    for line in config.lines().map(str::trim) {
        if line.starts_with('[') {
            remote = line == r#"[remote "origin"]"#;
        } else if remote
            && let Some((k, v)) = line.split_once('=')
            && k.trim().eq_ignore_ascii_case("url")
        {
            if value.is_some() {
                return None;
            }
            value = Some(normalize(v.trim().trim_matches('"')));
        }
    }
    value
}

fn external(path: &Path) -> bool {
    matches!(
        path.file_name()
            .and_then(|p| p.to_str())
            .unwrap_or("")
            .to_lowercase()
            .as_str(),
        "external_projects" | "zz_external_projects" | "third_party" | "vendor"
    )
}

pub(crate) fn checkout(home: &Path, path: &Path) -> Option<Checkout> {
    let path = checked(home, path)?;
    let start = if path.is_dir() {
        path.as_path()
    } else {
        path.parent()?
    };
    for root in start.ancestors().take_while(|p| p.starts_with(home)) {
        let entry = root.join(".git");
        if entry.symlink_metadata().is_ok() {
            let entry = checked(home, &entry)?;
            let git = if entry.is_dir() {
                entry
            } else {
                let marker = read(home, &entry)?;
                let (k, v) = marker.trim().split_once(':')?;
                if !k.eq_ignore_ascii_case("gitdir") {
                    return None;
                }
                checked(home, &root.join(v.trim()))?
            };
            if !git.is_dir() {
                return None;
            }
            let common = match read(home, &git.join("commondir")) {
                Some(dir) => checked(home, &git.join(dir.trim()))?,
                None => git.clone(),
            };
            return Some(Checkout {
                origin: origin(home, &common)?,
                git,
                common,
                home: home.into(),
            });
        }
        if external(root) || root.parent().is_some_and(external) {
            break;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    #[test]
    fn alias_above_root_does_not_authorize_links_inside_it() -> anyhow::Result<()> {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir()?;
        let base = dir.path().canonicalize()?;
        let real = base.join("real");
        let alias = base.join("alias");
        let repo = real.join("home/repo");
        fs::create_dir_all(repo.join(".git"))?;
        fs::write(
            repo.join(".git/config"),
            "[remote \"origin\"]\nurl = https://inside.invalid/a.git\n",
        )?;
        symlink(&real, &alias)?;
        let admitted = alias.join("home");
        assert!(checkout(&admitted, &admitted.join("repo")).is_some());
        assert!(checkout(&admitted, &repo).is_some());
        symlink(&repo, admitted.join("loopback"))?;
        assert!(checkout(&admitted, &real.join("home/loopback")).is_none());
        assert!(checkout(&admitted, &admitted.join("../home/repo")).is_none());
        Ok(())
    }
    #[test]
    fn never_discover_or_redirect_to_unowned_configs() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let outside = dir.path().join(".git");
        let home = dir.path().join("home");
        let repo = home.join("repo");
        let git = repo.join(".git");
        fs::create_dir_all(&repo)?;
        fs::create_dir(&outside)?;
        fs::write(
            outside.join("config"),
            "[remote \"origin\"]\nurl = https://outside.invalid/a.git\n",
        )?;
        assert!(checkout(&home, &repo).is_none());
        assert!(checkout(&home, dir.path()).is_none());
        fs::write(&git, format!("gitdir: {}", outside.display()))?;
        assert!(checkout(&home, &repo).is_none());
        fs::remove_file(&git)?;
        fs::create_dir(&git)?;
        fs::write(git.join("commondir"), "../../../.git")?;
        assert!(checkout(&home, &repo).is_none());
        fs::remove_file(git.join("commondir"))?;
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, home.join("redirect"))?;
            assert!(checkout(&home, &home.join("redirect")).is_none());
            fs::hard_link(outside.join("config"), git.join("config"))?;
            assert!(checkout(&home, &repo).is_none());
            fs::remove_file(git.join("config"))?;
        }
        fs::write(
            git.join("config"),
            "[remote \"origin\"]\nurl = https://inside.invalid/a.git\n",
        )?;
        let checkout = checkout(&home, &repo).unwrap();
        assert_eq!(checkout.origin, "https://inside.invalid/a");
        Ok(())
    }
}
