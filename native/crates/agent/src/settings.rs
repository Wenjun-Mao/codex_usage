use crate::{ApiError, Backend, private};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    env, fs,
    path::{Path, PathBuf},
};

fn configured(key: &str) -> Option<PathBuf> {
    env::var(key)
        .ok()
        .map(|val| val.trim().to_owned())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

fn profile() -> Result<PathBuf> {
    let key = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    configured(key).context("user profile is unavailable")
}

pub(crate) fn absolute(path: &Path, managed: bool) -> Result<PathBuf> {
    ensure!(!path.as_os_str().is_empty(), "empty collector path");
    let resolved = match path.strip_prefix("~") {
        Ok(rest) => profile()?.join(rest),
        Err(_) => path.to_owned(),
    };
    if managed {
        // Never give the editor's working directory authority over a path.
        return usage_profile::managed::local(&resolved);
    }
    let full = std::path::absolute(&resolved)?;
    ensure!(
        !full
            .components()
            .any(|p| p == std::path::Component::ParentDir),
        "parent traversal in collector path"
    );
    Ok(full)
}

fn validate_environment() -> Result<()> {
    for key in [
        "HOME",
        "USERPROFILE",
        "CODEX_HOME",
        "CODEX_USAGE_DATA_DIR",
        "XDG_CONFIG_HOME",
        "LOCALAPPDATA",
        "APPDATA",
    ] {
        let Some(raw) = env::var_os(key) else {
            continue;
        };
        let s = raw
            .to_str()
            .context("invalid collector environment path")?
            .trim();
        if s.is_empty() {
            continue;
        }
        let path = Path::new(s);
        if matches!(key, "CODEX_HOME" | "CODEX_USAGE_DATA_DIR") {
            absolute(path, true)?;
        } else {
            usage_profile::managed::local(path)?;
        }
    }
    Ok(())
}

fn default_home() -> Result<PathBuf> {
    if let Some(p) = usage_profile::Sandbox::explicit()? {
        return Ok(p.root().join(".codex"));
    }
    if let Some(home) = configured("CODEX_HOME") {
        return Ok(home);
    }
    let profile = match configured("USERPROFILE") {
        Some(p) => p,
        None => profile()?,
    };
    Ok(profile.join(".codex"))
}

fn settings_dir() -> Result<PathBuf> {
    if let Some(p) = usage_profile::Sandbox::explicit()? {
        return Ok(p.root().join("settings"));
    }
    if let Some(dir) = configured("CODEX_USAGE_DATA_DIR") {
        return Ok(dir);
    }
    if cfg!(target_os = "macos") {
        Ok(profile()?.join("Library/Application Support/Codex Usage"))
    } else if cfg!(windows) {
        Ok(match configured("LOCALAPPDATA") {
            Some(dir) => dir,
            None => profile()?.join("AppData/Local"),
        }
        .join("Codex Usage"))
    } else {
        Ok(match configured("XDG_CONFIG_HOME") {
            Some(dir) => dir,
            None => profile()?.join(".config"),
        }
        .join("codex-usage"))
    }
}

pub(crate) fn path(explicit: Option<PathBuf>, managed: bool) -> Result<PathBuf> {
    if managed {
        validate_environment()?;
    }
    let path = match explicit {
        Some(path) => path,
        None => settings_dir()?.join("settings.json"),
    };
    let path = absolute(&path, managed)?;
    ensure!(path.file_name().is_some(), "missing settings filename");
    if managed {
        // Admission checks each original component. Resolving the parent
        // first would hide redirects through aliased ancestors.
        return Ok(path);
    }
    // Project a new settings file through the nearest existing ancestor, so
    // a symlink above a missing configuration directory can't evade admission.
    let parent = path.parent().context("missing settings directory")?;
    if let Ok(meta) = parent.symlink_metadata() {
        ensure!(
            !private::alias(&meta),
            "refusing aliased settings directory"
        );
    }
    for dir in parent.ancestors() {
        match dir.symlink_metadata() {
            Ok(_) => return Ok(private::canonical(dir)?.join(path.strip_prefix(dir)?)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
        }
    }
    anyhow::bail!("settings directory cannot be resolved")
}

pub(crate) fn validate_sessions(home: &Path) -> Result<()> {
    let mut valid = false;
    for name in ["sessions", "archived_sessions"] {
        match fs::symlink_metadata(home.join(name)) {
            Ok(m) => {
                ensure!(!private::alias(&m), "refusing aliased session root");
                valid |= m.is_dir();
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
    }
    ensure!(
        valid,
        "Codex home has no sessions or archived_sessions directory"
    );
    Ok(())
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub(crate) struct Settings {
    pub codex_home: PathBuf,
    #[serde(default = "default_interval")]
    pub capture_interval_minutes: Option<u16>,
    #[serde(default)]
    background_capture: bool,
    #[serde(default)]
    daily_update_checks: bool,
    #[serde(default)]
    onboarding_complete: bool,
    #[serde(default)]
    native_onboarding_complete: bool,
    timezone: Option<String>,
    #[serde(default = "auto")]
    theme: String,
    #[serde(default = "enabled")]
    auto_project_transitions: bool,
    #[serde(default)]
    transfer_folder: String,
    schema_version: u32,
}

fn enabled() -> bool {
    true
}
fn auto() -> String {
    "auto".into()
}
fn default_interval() -> Option<u16> {
    Some(15)
}

impl Settings {
    pub fn load(path: &Path, selected: Option<&Path>) -> Result<Self> {
        Self::from_file(private::read(path)?.as_deref(), selected, false)
    }

    pub fn from_file(bytes: Option<&[u8]>, fallback: Option<&Path>, managed: bool) -> Result<Self> {
        let mut value = match bytes {
            Some(bytes) => {
                serde_json::from_slice::<Value>(bytes).context("invalid Codex Usage settings")?
            }
            None => {
                let home = match fallback {
                    Some(p) => p.to_owned(),
                    None => default_home()?,
                };
                json!({"schema_version":1,"codex_home":home.to_str().context("non-UTF8 home")?})
            }
        };
        ensure!(
            value.is_object() && value["codex_home"].is_string(),
            "expected Codex Usage settings with a home"
        );
        if managed {
            let home = value["codex_home"].as_str().context("missing home")?;
            value["codex_home"] = json!(absolute(Path::new(home), true)?);
        }
        Self::parse(value)
    }

    fn parse(mut value: Value) -> Result<Self> {
        // Older clients also persisted decimal strings for interval minutes.
        if let Some(raw) = value["capture_interval_minutes"].as_str() {
            value["capture_interval_minutes"] = json!(
                raw.trim()
                    .parse::<u16>()
                    .map_err(|_| ApiError::bad_request("invalid capture interval"))?
            );
        }
        let mut settings: Self = serde_json::from_value(value)
            .map_err(|_| ApiError::bad_request("invalid Codex Usage settings"))?;
        if settings.schema_version != 1 {
            return Err(ApiError::bad_request("unsupported settings schema; expected 1").into());
        }
        if !matches!(settings.capture_interval_minutes, None | Some(1..=1440)) {
            return Err(ApiError::bad_request(
                "capture interval must be Manual Only or between 1 and 1440 minutes",
            )
            .into());
        }
        if !matches!(settings.theme.as_str(), "auto" | "day" | "night") {
            return Err(ApiError::bad_request("unsupported theme").into());
        }
        settings.timezone = settings
            .timezone
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        settings.codex_home = absolute(&settings.codex_home, false)?;
        Ok(settings)
    }

    pub fn admitted_home(&mut self, backend: &dyn Backend, path: &Path) -> Result<PathBuf> {
        backend.admit(&self.codex_home, path)?;
        let home = private::canonical(&self.codex_home)?;
        if home != self.codex_home {
            backend.admit(&home, path)?;
        }
        ensure!(
            home.is_dir() && home.to_str().is_some(),
            "invalid Codex home"
        );
        ensure!(
            (!path.starts_with(home.join(".codex-usage"))
                || path == home.join(".codex-usage/settings.json"))
                && !path.starts_with(home.join("sessions"))
                && !path.starts_with(home.join("archived_sessions")),
            "settings must not overlap managed agent state"
        );
        self.codex_home = home.clone();
        Ok(home)
    }

    pub fn update(&self, changes: Value) -> Result<Self> {
        let mut current = json!(self);
        if let Value::Object(fields) = changes {
            for (key, value) in fields {
                match key.as_str() {
                    "codex_home" => {
                        if value != current["codex_home"] {
                            return Err(ApiError::bad_request(
                                "changing CODEX_HOME requires an agent restart",
                            )
                            .into());
                        }
                    }
                    "schema_version" | "transfer_folder" => {}
                    _ if current.get(&key).is_some() => current[&key] = value,
                    _ => {}
                }
            }
        }
        Self::parse(current)
    }

    pub fn save(&self, backend: &dyn Backend, path: &Path) -> Result<()> {
        backend.admit(&self.codex_home, path)?;
        private::write(path, &json!(self))
    }
}
