//! Negative filesystem cases and an explicit, non-networked app-server fixture.
#![cfg(feature = "marketplace")]

use anyhow::{Result, ensure};
use serde_json::json;
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
};

struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
    home: PathBuf,
    config: PathBuf,
}

impl Fixture {
    fn new() -> Result<Self> {
        let temp = tempfile::tempdir()?;
        let root = usage_profile::canonical(temp.path())?;
        let home = root.join("home");
        let config = root.join("config");
        fs::create_dir_all(home.join("sessions"))?;
        fs::create_dir(&config)?;
        Ok(Self {
            _temp: temp,
            root,
            home,
            config,
        })
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_codex-usage-agent"));
        cmd.env_clear()
            .current_dir(&self.root)
            .env("HOME", &self.root)
            .env("USERPROFILE", &self.root)
            .env("CODEX_HOME", &self.home)
            .env("CODEX_USAGE_DATA_DIR", &self.config)
            .env("CODEX_CLI_PATH", self.root.join("no-probe"))
            .env("PATH", self.root.join("bin"));
        #[cfg(windows)]
        for key in ["SystemRoot", "WINDIR", "COMSPEC", "TEMP", "TMP"] {
            if let Some(v) = std::env::var_os(key) {
                cmd.env(key, v);
            }
        }
        cmd
    }

    fn refused(&self, cmd: &mut Command) -> Result<()> {
        assert!(!cmd.output()?.status.success());
        assert!(!self.home.join(".codex-usage").exists());
        Ok(())
    }
}

fn ok(result: Output) -> Result<()> {
    ensure!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    Ok(())
}

#[test]
fn stale_selection_cannot_redirect_adoption_or_overwrite_setup() -> Result<()> {
    let f = Fixture::new()?;
    let other = f.root.join("other");
    fs::create_dir_all(other.join("sessions"))?;
    let settings = f.config.join("settings.json");
    let select = |path: &std::path::Path| {
        let mut cmd = f.command();
        cmd.arg("--set-codex-home").arg(path);
        cmd
    };
    ok(select(&other).output()?)?;
    let saved = fs::read(&settings)?;
    let mut capture = f.command();
    capture.arg("--capture-once");
    for mut cmd in [capture, select(&f.home)] {
        let out = cmd.arg("--expected-codex-home").arg(&f.home).output()?;
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains("CODEX_HOME changed"));
        assert_eq!(fs::read(&settings)?, saved);
        assert!(!f.home.join(".codex-usage").exists());
        assert!(!other.join(".codex-usage").exists());
    }
    ok(select(&f.home)
        .arg("--expected-codex-home")
        .arg(&other)
        .output()?)?;
    ok(f.command()
        .args(["--capture-once", "--expected-codex-home"])
        .arg(&f.home)
        .output()?)?;
    assert!(f.home.join(".codex-usage/usage-ledger.sqlite3").is_file());
    assert!(!other.join(".codex-usage").exists());
    Ok(())
}

#[test]
fn transient_launch_initializes_missing_settings_without_rewriting_existing_selection() -> Result<()>
{
    let f = Fixture::new()?;
    let settings = f.config.join("settings.json");
    let launch = || {
        f.command()
            .env_remove("CODEX_HOME")
            .arg("--settings-file")
            .arg(&settings)
            .arg("--parent-pid")
            .arg(std::process::id().to_string())
            .arg("--launch-id")
            .arg("a".repeat(48))
            .args(["--capture-once", "--expected-codex-home"])
            .arg(&f.home)
            .output()
    };
    ok(launch()?)?;
    let mut saved: serde_json::Value = serde_json::from_slice(&fs::read(&settings)?)?;
    assert_eq!(saved["codex_home"], json!(f.home));
    saved["preserve_me"] = json!("unrecognized setting");
    let bytes = serde_json::to_vec(&saved)?;
    fs::write(&settings, &bytes)?;
    ok(launch()?)?;
    assert_eq!(fs::read(&settings)?, bytes);
    assert!(!f.root.join(".codex").exists());
    Ok(())
}

#[test]
fn direct_managed_startup_preserves_absent_and_existing_settings() -> Result<()> {
    let f = Fixture::new()?;
    let settings = f.config.join("settings.json");
    fs::remove_dir(&f.config)?;
    for existing in [false, true] {
        let raw = json!({"schema_version":1,"codex_home":f.home,"fixture":true}).to_string();
        if existing {
            fs::create_dir(&f.config)?;
            fs::write(&settings, &raw)?;
        }
        for background in [false, true] {
            let mut cmd = f.command();
            if background {
                cmd.arg("--background");
            }
            ok(cmd.arg("--capture-once").output()?)?;
            if existing {
                assert_eq!(fs::read_to_string(&settings)?, raw);
            } else {
                assert!(!f.config.exists());
            }
        }
    }
    Ok(())
}

#[test]
fn home_spelling_requires_the_same_unlinked_directory() -> Result<()> {
    let f = Fixture::new()?;
    let other = f.root.join("HOME");
    let settings = f.config.join("settings.json");
    let different = !other.exists();
    if different {
        fs::create_dir_all(other.join("sessions"))?;
    }
    ok(f.command().arg("--set-codex-home").arg(&other).output()?)?;
    let saved = fs::read(&settings)?;
    let expected = |path: &std::path::Path| {
        f.command()
            .args(["--capture-once", "--expected-codex-home"])
            .arg(path)
            .output()
    };
    if different {
        assert!(!expected(&f.home)?.status.success());
    } else {
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&saved)?["codex_home"],
            json!(f.home)
        );
        ok(expected(&f.home)?)?;
        ok(expected(&other)?)?;
    }
    #[cfg(unix)]
    {
        let link = f.root.join("link");
        std::os::unix::fs::symlink(&other, &link)?;
        let result = expected(&link)?;
        assert!(!result.status.success());
        assert!(
            !f.command()
                .arg("--set-codex-home")
                .arg(link)
                .output()?
                .status
                .success()
        );
    }
    assert_eq!(fs::read(settings)?, saved);
    Ok(())
}

#[test]
fn audit_and_settings_are_not_arbitrary_output_grants() -> Result<()> {
    let f = Fixture::new()?;
    let settings = f.config.join("settings.json");
    let existing = f.config.join("prior.json");
    fs::write(&existing, b"not a collector file")?;
    for path in [
        &existing,
        &settings,
        &f.config.join("SETTINGS.JSON"),
        &f.config.join("startup.sh"),
        &f.root.join("outside.json"),
        &f.home.join("sessions/audit.json"),
        &f.config.join("../traversal.json"),
    ] {
        f.refused(
            f.command()
                .args(["--capture-once", "--capture-audit"])
                .arg(path),
        )?;
    }
    for path in [
        existing.clone(),
        f.config.join("script.sh"),
        f.home.join("auth.json"),
        f.home.join("sessions/settings.json"),
        f.home.join(".codex-usage/agent.json"),
        f.root.join("unrelated/.codex-usage/settings.json"),
    ] {
        f.refused(
            f.command()
                .arg("--settings-file")
                .arg(path)
                .arg("--set-codex-home")
                .arg(&f.home),
        )?;
    }
    assert_eq!(fs::read(&existing)?, b"not a collector file");
    let missing = f.root.join("absent");
    f.refused(
        f.command()
            .env("CODEX_USAGE_DATA_DIR", &missing)
            .args(["--capture-once", "--capture-audit"])
            .arg(missing.join("audit.json")),
    )?;
    assert!(!settings.exists());
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn service_status_uses_only_the_selected_account_without_loading_settings() -> Result<()> {
    use std::os::unix::fs::symlink;
    let f = Fixture::new()?;
    fs::write(f.config.join("settings.json"), b"missing home")?;
    let agents = f.root.join("Library/LaunchAgents");
    fs::create_dir_all(&agents)?;
    let output = f.command().arg("--service-status").output()?;
    let status: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(status["supported"], true);
    assert_eq!(status["installed"], false);
    assert!(std::path::Path::new(status["detail"].as_str().unwrap()).starts_with(&agents));
    fs::remove_dir(&agents)?;
    symlink(&f.config, &agents)?;
    f.refused(f.command().arg("--service-status"))?;
    assert_eq!(fs::read_dir(&f.config)?.count(), 1);
    Ok(())
}

#[cfg(unix)]
#[test]
fn refuses_linked_settings_and_state_before_control_or_reset() -> Result<()> {
    use std::os::unix::fs::symlink;
    let f = Fixture::new()?;
    let settings = f.config.join("settings.json");
    let target = f.root.join("target.json");
    let original = json!({"schema_version":1,"codex_home":f.home}).to_string();
    fs::write(&target, &original)?;
    for link in [false, true] {
        if link {
            symlink(&target, &settings)?;
        } else {
            fs::hard_link(&target, &settings)?;
        }
        f.refused(f.command().arg("--set-codex-home").arg(&f.home))?;
        f.refused(
            f.command()
                .args(["--reset-local-data", "--remove-settings"]),
        )?;
        fs::remove_file(&settings)?;
    }
    let alias = f.root.join("redirect");
    symlink(&f.root, &alias)?;
    f.refused(
        f.command()
            .arg("--settings-file")
            .arg(alias.join("missing/settings.json"))
            .arg("--set-codex-home")
            .arg(&f.home),
    )?;
    f.refused(f.command().arg("--set-codex-home").arg(alias.join("home")))?;
    let state = f.home.join(".codex-usage");
    symlink(&f.config, &state)?;
    assert!(
        !f.command()
            .arg("--reset-local-data")
            .output()?
            .status
            .success()
    );
    assert!(!f.command().arg("--capture-once").output()?.status.success());
    assert_eq!(fs::read_dir(&f.config)?.count(), 0);
    assert_eq!(fs::read_to_string(target)?, original);
    assert!(!f.root.join("missing").exists());
    Ok(())
}

// The test process is also the mock RPC peer. Send protocol frames on
// stderr only; the wrapper discards the test harness's stdout banner.
fn synthetic_rpc_server() -> Result<()> {
    use std::io::{self, BufRead};
    let expected = std::env::var_os("EXPECTED_CODEX_HOME").unwrap();
    assert_eq!(std::env::var_os("CODEX_HOME"), Some(expected));
    let mut lines = io::stdin().lock().lines();
    for (method, result) in [
        ("initialize", json!({})),
        ("initialized", json!(null)),
        ("account/read", json!({"account":{"planType":"pro"}})),
        (
            "account/rateLimits/read",
            json!({"rateLimits":{"primary":{"usedPercent":18}}}),
        ),
        (
            "account/usage/read",
            json!({"summary":{"lifetimeTokens":12345}}),
        ),
    ] {
        let msg: serde_json::Value = serde_json::from_str(&lines.next().unwrap()?)?;
        assert_eq!(msg["method"], method);
        if method == "initialize" {
            assert_eq!(
                msg["params"]["clientInfo"]["version"],
                env!("CARGO_PKG_VERSION")
            );
        }
        if method == "account/read" {
            assert_eq!(msg["params"]["refreshToken"], false);
            #[cfg(unix)]
            if std::env::var_os("TEST_REPLACE_HOME").is_some() {
                let home = PathBuf::from(std::env::var_os("CODEX_HOME").unwrap());
                ensure!(
                    home == std::env::current_dir()?.join("home"),
                    "not a fixture"
                );
                fs::rename(&home, home.with_file_name("original"))?;
                fs::create_dir_all(home.join("sessions"))?;
            }
        }
        if !result.is_null() {
            eprintln!("{}", json!({"id":msg["id"], "result":result}));
        }
    }
    Ok(())
}

#[test]
fn managed_probe_uses_selected_home_and_an_authoritative_override() -> Result<()> {
    if std::env::var("MARKETPLACE_TEST_SERVER").as_deref() == Ok("synthetic") {
        assert_eq!(std::env::args().nth(1).as_deref(), Some("--exact"));
        return synthetic_rpc_server();
    }
    let f = Fixture::new()?;
    let bin = f.root.join("bin");
    fs::create_dir(&bin)?;
    let executable = bin.join(if cfg!(windows) { "codex.cmd" } else { "codex" });
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::write(
            &executable,
            concat!(
                "#!/bin/sh\n",
                "test \"$1 $2\" = 'app-server --stdio' || exit 1\n",
                "exec \"$PROBE_FIXTURE\" --exact managed_probe_uses_selected_home_and_an_authoritative_override --nocapture 2>&1 1>/dev/null\n"
            ),
        )?;
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700))?;
    }
    #[cfg(windows)]
    fs::write(
        &executable,
        concat!(
            "@echo off\r\nif not \"%~1 %~2\"==\"app-server --stdio\" exit /b 1\r\n",
            "\"%PROBE_FIXTURE%\" --exact managed_probe_uses_selected_home_and_an_authoritative_override --nocapture 2>&1 1>nul\r\n"
        ),
    )?;
    ok(f.command().arg("--set-codex-home").arg(&f.home).output()?)?;
    for (path, success) in [
        (executable.clone(), true),
        (bin.join("absent"), false),
        (executable.strip_prefix(&f.root)?.to_owned(), false),
    ] {
        ok(f.command()
            .env("MARKETPLACE_TEST_SERVER", "synthetic")
            .env("PROBE_FIXTURE", std::env::current_exe()?)
            .env("EXPECTED_CODEX_HOME", &f.home)
            .env("CODEX_HOME", f.root.join("ignored"))
            .env("CODEX_CLI_PATH", path)
            .arg("--capture-once")
            .output()?)?;
        let db = usage_ledger::open_reader(&f.home.join(".codex-usage/usage-ledger.sqlite3"))?;
        let (tokens, diagnostics): (Option<i64>, String) = db.query_row(
            "select lifetime_tokens,diagnostics from quota_reads order by read_id desc limit 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        assert_eq!(tokens, success.then_some(12345));
        if !success {
            assert_eq!(diagnostics, "probe_unavailable");
        }
    }
    assert!(!f.root.join("ignored").exists());
    #[cfg(unix)]
    {
        let out = f
            .command()
            .env("MARKETPLACE_TEST_SERVER", "synthetic")
            .env("PROBE_FIXTURE", std::env::current_exe()?)
            .env("EXPECTED_CODEX_HOME", &f.home)
            .env("CODEX_CLI_PATH", &executable)
            .env("TEST_REPLACE_HOME", "yes")
            .arg("--capture-once")
            .output()?;
        assert!(!out.status.success());
        assert!(
            f.root
                .join("original/.codex-usage/usage-ledger.sqlite3")
                .is_file()
        );
        assert!(!f.home.join(".codex-usage").exists());
    }
    Ok(())
}
