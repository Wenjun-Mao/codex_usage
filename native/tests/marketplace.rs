//! Only child processes select the managed profile. No inherited account,
//! installation discovery, native profile, service manager or developer home.
use anyhow::{Result, ensure};
use serde_json::Value;
#[cfg(feature = "marketplace")]
use serde_json::json;
use std::{fs, path::Path, process::Command};
use usage_profile::{PROFILE, TEMP};

#[cfg(feature = "marketplace")]
#[path = "../crates/legacy/tests/common/mod.rs"]
mod legacy;

fn command(root: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_codex-usage-agent"));
    cmd.env_clear()
        .current_dir(root)
        .env("HOME", root)
        .env("USERPROFILE", root)
        .env("LOCALAPPDATA", root.join("local"))
        .env("APPDATA", root.join("roaming"))
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("CODEX_CLI_PATH", root.join("missing-probe"))
        .env("PATH", root.join("bin"));
    #[cfg(windows)]
    for key in ["SystemRoot", "WINDIR", "COMSPEC", "TEMP", "TMP"] {
        if let Some(value) = std::env::var_os(key) {
            cmd.env(key, value);
        }
    }
    cmd
}

fn success(cmd: &mut Command) -> Result<Vec<u8>> {
    let out = cmd.output()?;
    ensure!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(out.stdout)
}

#[test]
fn identity_is_build_and_selector_only() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = usage_profile::canonical(temp.path())?;
    let invalid = root.join("invalid.json");
    fs::write(&invalid, b"not settings")?;
    for (sandbox, profile) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut cmd = command(&root);
        if sandbox {
            cmd.env(TEMP, root.join("absent"));
        }
        if profile {
            cmd.env(PROFILE, "");
        }
        let value: Value = serde_json::from_slice(&success(
            cmd.arg("--settings-file")
                .arg(&invalid)
                .arg("--sqlite-runtime"),
        )?)?;
        assert_eq!(value["collector_version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(
            value["managed_rollout"],
            cfg!(feature = "marketplace") && !sandbox && !profile
        );
        assert!(value["source_id"].is_string());
    }
    assert_eq!(fs::read_dir(&root)?.count(), 1);
    Ok(())
}

#[test]
fn absent_feature_invalid_selectors_and_forgotten_markers_never_adopt() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = usage_profile::canonical(temp.path())?;
    let home = root.join(".codex");
    fs::create_dir_all(home.join("sessions"))?;
    let run = || {
        let mut cmd = command(&root);
        cmd.arg("--capture-once");
        cmd
    };
    if !cfg!(feature = "marketplace") {
        assert!(!run().output()?.status.success());
    }
    for key in [PROFILE, TEMP] {
        for value in [Path::new(""), root.as_path()] {
            assert!(!run().env(key, value).output()?.status.success());
        }
    }
    for name in [".codex-usage-sandbox", ".codex-usage-profile"] {
        let path = root.join(name);
        fs::write(&path, "invalid")?;
        assert!(!run().output()?.status.success());
        fs::remove_file(path)?;
    }
    assert!(!home.join(".codex-usage").exists());
    Ok(())
}

#[cfg(feature = "marketplace")]
#[test]
fn managed_paths_do_not_inherit_the_editors_working_directory() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = usage_profile::canonical(temp.path())?;
    let home = root.join(".codex");
    fs::create_dir_all(home.join("sessions"))?;
    let settings = root.join("control.json");
    let run = || {
        let mut cmd = command(&root);
        cmd.arg("--settings-file").arg(&settings);
        cmd
    };
    for key in [
        "HOME",
        "USERPROFILE",
        "CODEX_HOME",
        "CODEX_USAGE_DATA_DIR",
        "XDG_CONFIG_HOME",
        "LOCALAPPDATA",
        "APPDATA",
    ] {
        let mut cmd = run();
        cmd.env(key, ".codex").arg("--capture-once");
        assert!(!cmd.output()?.status.success(), "{key}");
    }
    assert!(
        !command(&root)
            .args(["--settings-file", "control.json", "--capture-once"])
            .output()?
            .status
            .success()
    );
    assert!(
        !run()
            .args(["--set-codex-home", ".codex"])
            .output()?
            .status
            .success()
    );
    assert!(
        !run()
            .args(["--capture-once", "--capture-audit", "audit.json"])
            .output()?
            .status
            .success()
    );
    assert!(!settings.exists());
    fs::write(
        &settings,
        json!({"schema_version":1,"codex_home":".codex"}).to_string(),
    )?;
    assert!(!run().arg("--capture-once").output()?.status.success());
    assert!(
        !run()
            .args(["--reset-local-data", "--remove-settings"])
            .output()?
            .status
            .success()
    );
    assert!(!home.join(".codex-usage").exists());
    assert!(!root.join("audit.json").exists());
    fs::remove_file(settings)?;
    success(
        command(&root)
            .env("CODEX_HOME", "~/.codex")
            .env("CODEX_USAGE_DATA_DIR", "~/cfg")
            .arg("--capture-once"),
    )?;
    assert!(home.join(".codex-usage/usage-ledger.sqlite3").is_file());
    Ok(())
}

#[cfg(feature = "marketplace")]
#[test]
fn standard_settings_control_and_detached_reset() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = usage_profile::canonical(temp.path())?;
    let home = root.join("selected home");
    fs::create_dir_all(home.join("archived_sessions"))?;
    let settings = root.join(if cfg!(target_os = "macos") {
        "Library/Application Support/Codex Usage/settings.json"
    } else if cfg!(windows) {
        "local/Codex Usage/settings.json"
    } else {
        "config/codex-usage/settings.json"
    });
    let reply = success(command(&root).arg("--set-codex-home").arg(&home))?;
    assert_eq!(
        serde_json::from_slice::<Value>(&reply)?["codex_home"],
        json!(home)
    );
    assert!(settings.is_file());
    assert!(!home.join(".codex-usage").exists());
    success(
        command(&root)
            .env("CODEX_HOME", root.join("ignored"))
            .arg("--capture-once"),
    )?;
    let state = home.join(".codex-usage");
    let ledger = state.join("usage-ledger.sqlite3");
    assert!(ledger.is_file());
    fs::write(state.join("keep"), b"untouched")?;
    success(command(&root).arg("--reset-local-data"))?;
    assert!(!ledger.exists() && settings.is_file());
    assert_eq!(fs::read(state.join("keep"))?, b"untouched");
    success(command(&root).arg("--capture-once"))?;
    let moved = root.join("moved");
    fs::rename(&home, &moved)?;
    success(command(&root).args(["--reset-local-data", "--remove-settings"]))?;
    assert!(!home.exists() && !settings.exists());
    assert!(moved.join(".codex-usage/usage-ledger.sqlite3").is_file());
    Ok(())
}

#[cfg(feature = "marketplace")]
mod api {
    use super::*;
    use anyhow::Context;
    use std::{
        io::{Read, Write},
        net::{Ipv4Addr, TcpStream},
        process::Child,
        thread,
        time::{Duration, Instant},
    };

    const WAIT: Duration = Duration::from_secs(15);
    struct Agent(Child);

    impl Drop for Agent {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    impl Agent {
        fn descriptor(&mut self, home: &Path) -> Result<Value> {
            let start = Instant::now();
            loop {
                ensure!(self.0.try_wait()?.is_none(), "agent exited");
                ensure!(start.elapsed() < WAIT, "startup timeout");
                if let Ok(bytes) = fs::read(home.join(".codex-usage/agent.json")) {
                    let d: Value = serde_json::from_slice(&bytes)?;
                    ensure!(d["pid"] == self.0.id(), "unexpected owner");
                    let status = request(&d, "/v1/status", None, 200)?;
                    if status["capture_running"] == false {
                        assert_eq!(status["last_capture_outcome"], "success");
                        return Ok(d);
                    }
                }
                thread::sleep(Duration::from_millis(20));
            }
        }

        fn stop(mut self, d: &Value) -> Result<()> {
            request(d, "/v1/shutdown", Some(json!({})), 202)?;
            let start = Instant::now();
            while self.0.try_wait()?.is_none() {
                ensure!(start.elapsed() < WAIT, "shutdown timeout");
                thread::sleep(Duration::from_millis(20));
            }
            ensure!(self.0.wait()?.success(), "agent shutdown failed");
            Ok(())
        }
    }

    fn request(d: &Value, path: &str, body: Option<Value>, expected: u16) -> Result<Value> {
        let port = u16::try_from(d["port"].as_u64().context("port")?)?;
        let token = d["token"].as_str().context("token")?;
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port))?;
        stream.set_read_timeout(Some(WAIT))?;
        let method = if body.is_some() { "POST" } else { "GET" };
        let data = body.map(|v| v.to_string()).unwrap_or_default();
        write!(
            stream,
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\
            Authorization: Bearer {token}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{data}",
            data.len()
        )?;
        let mut raw = String::new();
        stream.read_to_string(&mut raw)?;
        let (head, reply) = raw.split_once("\r\n\r\n").context("no HTTP reply")?;
        ensure!(
            head.starts_with(&format!("HTTP/1.1 {expected} ")),
            "{method} {path}: {head}"
        );
        ensure!(
            head.contains("Cache-Control: no-store"),
            "private response cached"
        );
        Ok(serde_json::from_str(reply)?)
    }

    #[test]
    fn vscode_controls_launch_api_and_legacy_import_stay_in_scope() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = usage_profile::canonical(temp.path())?;
        let home = root.join("chosen home");
        let settings = root.join("custom/collector.json");
        let audit = root.join("custom/audit.json");
        let outside = root.join("other.json");
        fs::create_dir_all(home.join("sessions"))?;
        let cache = home.join(".codex-usage-cache/usage-cache-v9.sqlite3");
        legacy::make(&cache, "task", &[23])?;
        let editor = root.join(if cfg!(target_os = "macos") {
            "Library/Application Support"
        } else if cfg!(windows) {
            "roaming"
        } else {
            "config"
        }).join("Code/User/globalStorage/wenjun-mao.codex-usage-dashboard/cache/usage-cache-v9.sqlite3");
        legacy::make(&editor, "older-task", &[13])?;
        let cmd = || {
            let mut cmd = command(&root);
            cmd.arg("--settings-file").arg(&settings);
            cmd
        };
        success(cmd().arg("--set-codex-home").arg(&home))?;
        let parent = std::process::id();
        let launch = "a".repeat(48);
        let mut agent = Agent(
            cmd()
                .arg("--parent-pid")
                .arg(parent.to_string())
                .arg("--launch-id")
                .arg(&launch)
                .arg("--capture-audit")
                .arg(&audit)
                .env("CODEX_USAGE_LEGACY_CACHE_PATHS", &cache)
                .spawn()?,
        );
        let d = agent.descriptor(&home)?;
        assert_eq!(d["process_owner"], "transient");
        assert_eq!(d["launch_id"], launch);
        assert_eq!(d["parent_pid"], parent);
        assert_eq!(d["codex_home"], json!(home));
        let mut invalid = d.clone();
        invalid["token"] = json!("invalid");
        request(&invalid, "/v1/status", None, 401)?;
        assert_eq!(request(&d, "/v1/health", None, 200)?["ok"], true);
        assert_eq!(cmd().arg("--capture-once").output()?.status.code(), Some(2));
        assert!(
            !cmd()
                .args(["--reset-local-data", "--remove-settings"])
                .output()?
                .status
                .success()
        );
        request(&d, "/v1/settings", Some(json!({"codex_home":root})), 400)?;
        let saved = request(
            &d,
            "/v1/settings",
            Some(json!({"theme":"night",
            "transfer_folder":outside,"capture_interval_minutes":null})),
            200,
        )?;
        assert_eq!(saved["theme"], "night");
        assert_eq!(saved["transfer_folder"], "");
        assert_eq!(
            serde_json::from_slice::<Value>(&fs::read(&settings)?)?,
            saved
        );
        let capture = request(&d, "/v1/capture", Some(json!({"audit_path":outside})), 200)?;
        assert!(!outside.exists());
        let evidence: Value = serde_json::from_slice(&fs::read(&audit)?)?;
        assert_eq!(evidence["engine"], "native-rust");
        assert_eq!(evidence["capture_run_id"], capture["run_id"]);
        let plan = request(&d, "/v1/migration/plan", None, 200)?;
        let candidates = plan["candidates"].as_array().unwrap();
        for source in [&cache, &editor] {
            assert!(
                candidates
                    .iter()
                    .any(|c| Path::new(c["path"].as_str().unwrap()) == source)
            );
        }
        request(
            &d,
            "/v1/migration/run",
            Some(json!({"precedence":{"task":outside}})),
            400,
        )?;
        let result = request(&d, "/v1/migration/run", Some(json!({})), 200)?;
        assert_eq!(result["imported_caches"], 2);
        let report = request(&d, "/v1/report?range=all", None, 200)?;
        assert!(report["html"].is_string());
        fs::write(&audit, b"unrelated replacement")?;
        request(&d, "/v1/capture", Some(json!({})), 500)?;
        assert_eq!(fs::read(&audit)?, b"unrelated replacement");
        agent.stop(&d)?;
        assert!(!home.join(".codex-usage/agent.json").exists());
        assert!(cache.is_file());
        let mut agent = Agent(
            cmd()
                .env("CODEX_USAGE_LEGACY_CACHE_PATHS", &outside)
                .spawn()?,
        );
        let d = agent.descriptor(&home)?;
        request(&d, "/v1/migration/plan", None, 500)?;
        request(&d, "/v1/migration/run", Some(json!({})), 500)?;
        agent.stop(&d)?;
        Ok(())
    }
}
