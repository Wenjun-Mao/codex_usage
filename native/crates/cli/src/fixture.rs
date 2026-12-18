//! Explicit fixture admission. Never discover a profile, contact a collector,
//! or repurpose the agent's ledger as the CLI parser cache.
use crate::args::{Cli, Command};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, Write},
    path::{Component, Path, PathBuf},
};
use tempfile::NamedTempFile;

pub struct Fixture {
    pub home: PathBuf,
    pub roots: Vec<PathBuf>,
    pub settings: Value,
    pub scratch: PathBuf,
    pub standalone: bool,
}

fn metadata(path: &Path) -> Result<Option<fs::Metadata>> {
    match path.symlink_metadata() {
        Ok(m) => {
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                ensure!(m.file_attributes() & 0x400 == 0, "refusing reparse point");
                if m.is_file() {
                    usage_profile::windows::regular(path)?;
                }
            }
            ensure!(!m.is_symlink(), "refusing symlink: {}", path.display());
            Ok(Some(m))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn check_file(m: &fs::Metadata) -> Result<()> {
    ensure!(m.is_file(), "expected regular fixture file");
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(m.nlink() == 1, "refusing linked fixture file");
    }
    Ok(())
}

pub fn regular(path: &Path) -> Result<bool> {
    let Some(m) = metadata(path)? else {
        return Ok(false);
    };
    check_file(&m)?;
    Ok(true)
}

// The CLI accepts only explicitly owned homes. Check the full input tree
// before a parser or a storage worker opens a file, including nested aliases.
fn check_sessions(dir: &Path) -> Result<()> {
    for entry in walkdir::WalkDir::new(dir)
        .follow_links(false)
        .follow_root_links(false)
    {
        let entry = entry?;
        let m = metadata(entry.path())?.context("fixture entry disappeared")?;
        if !m.is_dir() {
            check_file(&m)?;
        }
    }
    Ok(())
}

fn check_directory_chain(dir: &Path) -> Result<()> {
    for path in dir.ancestors().collect::<Vec<_>>().into_iter().rev() {
        ensure!(
            metadata(path)?.is_some_and(|m| m.is_dir()),
            "expected a real sandbox directory"
        );
    }
    Ok(())
}

fn absolute(path: &Path) -> Result<PathBuf> {
    ensure!(
        path.is_absolute() && !path.components().any(|c| matches!(c, Component::ParentDir)),
        "expected an absolute sandbox path without parent traversal"
    );
    #[cfg(target_os = "macos")]
    for alias in ["/var", "/tmp"] {
        if let Ok(relative) = path.strip_prefix(alias) {
            return Ok(Path::new("/private").join(&alias[1..]).join(relative));
        }
    }
    #[cfg(windows)]
    {
        // TEMP can spell the account directory with an 8.3 alias while
        // profile discovery uses the long name. Never resolve a user suffix.
        let temp = std::env::temp_dir();
        if temp.is_absolute()
            && temp.parent().is_some()
            && let Ok(relative) = path.strip_prefix(&temp)
        {
            check_directory_chain(&temp)?;
            return Ok(usage_profile::canonical(&temp)?.join(relative));
        }
    }
    Ok(path.to_path_buf())
}

fn scratch(input: Option<&Path>) -> Result<PathBuf> {
    let root = absolute(input.context("CODEX_USAGE_NATIVE_SANDBOX is required")?)?;
    let bases = [std::env::temp_dir(), PathBuf::from("/tmp")];
    ensure!(
        bases
            .iter()
            .filter_map(|b| absolute(b).ok())
            .any(|b| b.parent().is_some() && root != b && root.starts_with(b)),
        "expected a disposable sandbox in temporary storage"
    );
    check_directory_chain(&root)?;
    let marker = root.join(".codex-usage-sandbox");
    let expected = b"codex-usage-test-v1\n";
    ensure!(
        regular(&marker)? && marker.metadata()?.len() == expected.len() as u64,
        "missing or invalid .codex-usage-sandbox marker"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = marker.metadata()?;
        let dir = root.metadata()?;
        // SAFETY: geteuid takes no arguments or pointers.
        let uid = unsafe { libc::geteuid() };
        ensure!(
            dir.uid() == uid && m.uid() == uid && dir.mode() & 0o077 == 0 && m.mode() & 0o077 == 0,
            "sandbox and marker must be private"
        );
    }
    ensure!(fs::read(marker)? == expected, "wrong sandbox marker");
    Ok(root)
}

fn contained(root: &Path, input: &Path) -> Result<PathBuf> {
    let path = absolute(input)?;
    ensure!(
        path != root && path != root.join(".codex-usage-sandbox"),
        "expected a sandbox child"
    );
    let mut current = root.to_path_buf();
    for part in path
        .strip_prefix(root)
        .context("path outside disposable sandbox")?
        .components()
    {
        current.push(part);
        if let Some(m) = metadata(&current)? {
            ensure!(current == path || m.is_dir(), "invalid sandbox directory");
        }
    }
    Ok(current)
}

impl Fixture {
    pub fn open(args: &Cli, sandbox: Option<&Path>) -> Result<Self> {
        let active = usage_profile::Sandbox::explicit()?;
        let standalone = active.is_some();
        let (scratch, home) = if let Some(scope) = active {
            ensure!(sandbox.is_none(), "ambiguous CLI scope");
            let home = args
                .codex_home
                .clone()
                .unwrap_or_else(|| scope.root().join(".codex"));
            scope.profile(&home)?;
            (scope.root().to_owned(), home)
        } else {
            let input = args
                .codex_home
                .as_deref()
                .context("--codex-home is required for a disposable sandbox")?;
            let root = scratch(sandbox)?;
            let home = contained(&root, input)?;
            (root, home)
        };
        ensure!(
            home.is_dir() && home.to_str().is_some(),
            "invalid fixture home"
        );
        let mut roots = Vec::new();
        for name in ["sessions", "archived_sessions"] {
            let dir = home.join(name);
            if let Some(m) = metadata(&dir)? {
                ensure!(m.is_dir(), "expected a directory: {}", dir.display());
                check_sessions(&dir)?;
                roots.push(dir);
            }
        }
        ensure!(
            !roots.is_empty(),
            "Codex home has no sessions or archived_sessions directory"
        );
        if let Some(m) = metadata(&home.join(".codex-usage"))? {
            ensure!(m.is_dir(), "invalid fixture state directory");
        }
        for suffix in ["", "-shm", "-wal", "-journal"] {
            regular(&home.join(format!("state_5.sqlite{suffix}")))?;
        }
        regular(&home.join("session_index.jsonl"))?;
        let mut fixture = Self {
            home,
            roots,
            scratch,
            standalone,
            settings: Value::Null,
        };
        fixture.settings = fixture.load_settings(args)?;
        Ok(fixture)
    }

    fn load_settings(&self, args: &Cli) -> Result<Value> {
        let path = match &args.settings {
            Some(p) => self.local_path(p)?,
            None if self.standalone => {
                self.local_path(&self.scratch.join("settings/settings.json"))?
            }
            None => self.home.join(".codex-usage/settings.json"),
        };
        let mut value = if regular(&path)? {
            ensure!(
                path.metadata()?.len() <= 1024 * 1024,
                "settings file too large"
            );
            let settings: Value = serde_json::from_slice(&fs::read(&path)?)
                .context("invalid Codex Usage settings")?;
            ensure!(
                settings.is_object() && settings["schema_version"] == 1,
                "expected settings schema version 1"
            );
            ensure!(
                matches!(settings.get("theme"), None | Some(Value::String(_)))
                    && matches!(
                        settings["theme"].as_str(),
                        None | Some("auto" | "day" | "night")
                    ),
                "invalid theme"
            );
            ensure!(
                settings
                    .get("timezone")
                    .is_none_or(|v| v.is_string() || v.is_null()),
                "invalid timezone"
            );
            ensure!(
                settings
                    .get("auto_project_transitions")
                    .is_none_or(Value::is_boolean),
                "invalid auto_project_transitions"
            );
            settings
        } else {
            ensure!(args.settings.is_none(), "settings file not found");
            json!({"schema_version":1})
        };
        let options = args.command.options();
        let zone = options
            .and_then(|o| o.timezone.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| value["timezone"].as_str().map(str::trim));
        let transitions = matches!(args.command, Command::Transitions(_))
            || (value["auto_project_transitions"].as_bool().unwrap_or(true)
                && !options.is_some_and(|o| o.no_auto_transitions));
        value["timezone"] = json!(zone);
        value["auto_project_transitions"] = json!(transitions);
        value["codex_home"] = json!(self.home);
        if value.get("theme").is_none() {
            value["theme"] = json!("auto");
        }
        Ok(value)
    }

    pub fn cache(&self) -> PathBuf {
        self.home.join(".codex-usage/cli/usage-cache.sqlite3")
    }

    fn local_path(&self, path: &Path) -> Result<PathBuf> {
        ensure!(
            !path.components().any(|p| matches!(p, Component::ParentDir)),
            "parent traversal is not allowed"
        );
        contained(&self.scratch, &std::path::absolute(path)?)
    }

    pub fn destination(&self, path: &Path) -> Result<PathBuf> {
        let dest = self.local_path(path)?;
        if self.standalone {
            ensure!(
                dest.starts_with(self.scratch.join("exports")),
                "choose an output in the profile's exports directory"
            );
        }
        for part in dest.strip_prefix(&self.scratch)?.components() {
            let name = part.as_os_str().to_string_lossy().to_ascii_lowercase();
            ensure!(
                !name.starts_with("state_5.sqlite")
                    && !matches!(
                        name.trim_end_matches([' ', '.']),
                        "sessions"
                            | "archived_sessions"
                            | ".codex-usage"
                            | "session_index.jsonl"
                            | ".codex-usage-sandbox"
                            | ".codex-usage-profile"
                    ),
                "cannot write into managed fixture state"
            );
        }
        Ok(dest)
    }

    pub fn output(&self, path: &Path) -> Result<PathBuf> {
        let dest = self.destination(path)?;
        ensure!(
            metadata(&dest)?.is_none(),
            "refusing to overwrite {}",
            path.display()
        );
        Ok(dest)
    }

    pub fn publish(
        &self,
        path: &Path,
        write: impl FnOnce(&mut dyn Write) -> Result<()>,
    ) -> Result<()> {
        let dest = self.output(path)?;
        let dir = dest.parent().context("missing output directory")?;
        fs::create_dir_all(dir)?;
        ensure!(self.output(path)? == dest, "output directory changed");
        let mut temp = NamedTempFile::new_in(dir)?;
        write(&mut temp)?;
        temp.flush()?;
        temp.as_file().sync_all()?;
        temp.persist_noclobber(dest).map_err(|e| e.error)?;
        Ok(())
    }
}
