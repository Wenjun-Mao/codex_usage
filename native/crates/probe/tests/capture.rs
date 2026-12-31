use anyhow::Result;
use serde_json::Value;
#[cfg(unix)]
use serde_json::json;
use std::{fs, path::Path, process::Command};
use usage_ledger::{open_writer, revision};
use usage_probe::{capture, diagnostics};

#[cfg(unix)]
fn fixture(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::write(
        path,
        r#"#!/bin/sh
set -eu
test "$1" = app-server
test "$2" = --stdio
test "$CODEX_HOME" = "$HOME/home"
echo $$ > "$HOME/pid"
while IFS= read -r message; do
  echo "$message" >> "$HOME/audit"
  case "$message" in
    *'"method":"initialize"'*)
      if [ "$SCENARIO" = bad ]; then echo '[]'; exit; fi
      echo '{"id":1,"result":{}}'
      ;;
    *'"method":"initialized"'*) ;;
    *'"method":"account/read"'*)
      echo '{"method":"notification","params":{"private":"SECRET"}}'
      echo '{"id":98,"result":{"wrong":true}}'
      echo '{"id":"server","method":"unhandled"}'
      IFS= read -r reply
      echo "$reply" >> "$HOME/audit"
      echo '{"id":2,"result":{"account":{"planType":"pro","email":"SECRET"}}}'
      ;;
    *'"method":"account/rateLimits/read"'*)
      if [ "$SCENARIO" = empty ]; then echo '{"id":3,"result":{"rateLimitsByLimitId":{}}}'; continue; fi
      echo '{"id":3,"result":{"rateLimitResetCredits":{"availableCount":3,"secret":"SECRET"},"rateLimitsByLimitId":{"codex":{"primary":{"usedPercent":31.5,"windowDurationMins":300,"resetsAt":2000000000},"secondary":{"usedPercent":20,"windowDurationMins":10080},"credits":{"balance":"42.500","hasCredits":true,"unlimited":false}}}}}'
      ;;
    *'"method":"account/usage/read"'*)
      case "$SCENARIO" in
        partial) echo '{"id":4,"error":{"message":"SECRET"}}' ;;
        oversize) printf '%0262145d\n' 1 ;;
        *) echo '{"id":4,"result":{"summary":{"lifetimeTokens":987654321}}}' ;;
      esac
      ;;
    *) exit 1 ;;
  esac
done
"#,
    )?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    Ok(())
}

#[cfg(windows)]
fn fixture(path: &Path) -> Result<()> {
    // cmd's SET /P can discard the next RPC when initialized and account/read
    // arrive together. Use the test executable's buffered reader. Only the
    // helper's stderr carries protocol frames, never the test harness banner.
    fs::write(
        path,
        "@echo off\r\nif not \"%~1 %~2\"==\"app-server --stdio\" exit /b 1\r\nset \"PROBE_CHILD=server\"\r\n\"%PROBE_FIXTURE%\" --exact successful_probe_persists_only_metadata_then_failed_override_is_stale --nocapture 2>&1 1>nul\r\n",
    )?;
    Ok(())
}

#[cfg(windows)]
fn windows_server() -> Result<()> {
    use std::io::{self, BufRead};
    let mut input = io::stdin().lock().lines();
    for (method, reply) in [
        ("initialize", r#"{"id":1,"result":{}}"#),
        ("initialized", ""),
        (
            "account/read",
            r#"{"id":2,"result":{"account":{"planType":"pro"}}}"#,
        ),
        (
            "account/rateLimits/read",
            r#"{"id":3,"result":{"rateLimits":{"primary":{"usedPercent":31.5},"credits":{"balance":"42.500"}}}}"#,
        ),
        (
            "account/usage/read",
            r#"{"id":4,"result":{"summary":{"lifetimeTokens":987654321}}}"#,
        ),
    ] {
        let message: Value = serde_json::from_str(&input.next().expect("request")?)?;
        assert_eq!(message["method"], method);
        if !reply.is_empty() {
            eprintln!("{reply}");
        }
    }
    Ok(())
}

// Run capture in an isolated child. Never mutate the environment of the
// parallel test runner, or let discovery fall back to an installed account.
fn run(home: &Path, scenario: &str) -> Result<Value> {
    let path = home.join(if cfg!(windows) { "fake.cmd" } else { "fake" });
    if scenario != "missing" {
        fixture(&path)?;
    }
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.env_clear()
        .env("HOME", home)
        .env("SCENARIO", scenario)
        .env("CODEX_CLI_PATH", &path)
        .env("PROBE_CHILD", "synthetic")
        .current_dir(home)
        .args([
            "--exact",
            stringify!(successful_probe_persists_only_metadata_then_failed_override_is_stale),
            "--nocapture",
        ]);
    #[cfg(windows)]
    cmd.env("PROBE_FIXTURE", std::env::current_exe()?);
    #[cfg(windows)]
    for name in ["SYSTEMROOT", "COMSPEC", "WINDIR", "PATH", "TEMP"] {
        if let Some(v) = std::env::var_os(name) {
            cmd.env(name, v);
        }
    }
    let result = cmd.output()?;
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let db = usage_ledger::open_reader(&home.join("ledger"))?;
    Ok(serde_json::from_str(
        diagnostics(&db)?["text"].as_str().unwrap(),
    )?)
}

fn synthetic_capture() -> Result<()> {
    let root = std::env::current_dir()?;
    let exe = root.join(if cfg!(windows) { "fake.cmd" } else { "fake" });
    assert_eq!(std::env::var_os("CODEX_CLI_PATH").unwrap(), exe.as_os_str());
    let mut db = open_writer(&root.join("ledger"))?;
    let prior = revision(&db)?;
    capture(&mut db, &root.join("home"), 77)?;
    assert_eq!(revision(&db)?, prior + 1);
    assert!(db.is_autocommit());
    Ok(())
}

fn sandbox() -> Result<tempfile::TempDir> {
    let root = tempfile::tempdir()?;
    fs::create_dir(root.path().join("home"))?;
    Ok(root)
}

#[test]
fn successful_probe_persists_only_metadata_then_failed_override_is_stale() -> Result<()> {
    if let Ok(role) = std::env::var("PROBE_CHILD") {
        assert_eq!(std::env::args().nth(1).as_deref(), Some("--exact"));
        return match role.as_str() {
            "synthetic" => synthetic_capture(),
            #[cfg(windows)]
            "server" => windows_server(),
            _ => panic!("unknown probe child"),
        };
    }
    let root = sandbox()?;
    #[cfg(windows)]
    let home = usage_profile::canonical(root.path())?;
    #[cfg(not(windows))]
    let home = root.path().canonicalize()?;
    let report = run(&home, "full")?;
    assert_eq!(report["probe_code"], "none");
    assert_eq!(report["probe"]["probe_status"], "fresh");
    assert_eq!(report["probe"]["plan"], "pro");
    let db = usage_ledger::open_reader(&home.join("ledger"))?;
    let row: (i64, i64, String) = db.query_row(
        "select capture_run_id,lifetime_tokens,balance
        from quota_reads join credit_observations using(read_id)",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    assert_eq!(row, (77, 987654321, "42.500".into()));
    let found: bool = db.query_row(
        "select exists(select 1 from quota_provenance join quota_observations
        using(observation_key) where source_key='read:1' and provenance='live' and plan='pro'
        and limit_id='codex' and slot='primary' and used_percent=31.5)",
        [],
        |r| r.get(0),
    )?;
    assert!(found);
    drop(db);
    #[cfg(unix)]
    {
        let requests: Vec<Value> = fs::read_to_string(home.join("audit"))?
            .lines()
            .map(serde_json::from_str)
            .collect::<serde_json::Result<_>>()?;
        assert_eq!(requests.len(), 6);
        assert_eq!(requests[0]["method"], "initialize");
        assert_eq!(requests[1], json!({"method":"initialized","params":{}}));
        assert_eq!(
            requests[2],
            json!({"method":"account/read","params":{"refreshToken":false},"id":2})
        );
        assert_eq!(requests[3]["error"]["code"], -32601);
        assert_eq!(requests[4]["method"], "account/rateLimits/read");
        assert_eq!(requests[5]["method"], "account/usage/read");
        let pid: i32 = fs::read_to_string(home.join("pid"))?.trim().parse()?;
        // SAFETY: signal zero only checks existence of the owned fixture.
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
    }
    fs::remove_file(home.join(if cfg!(windows) { "fake.cmd" } else { "fake" }))?;
    let stale = run(&home, "missing")?;
    assert_eq!(stale["probe_code"], "probe_unavailable");
    assert_eq!(stale["probe"]["probe_status"], "stale");
    assert_eq!(
        stale["probe"]["last_observed_at"],
        report["probe"]["last_observed_at"]
    );
    assert_eq!(stale["probe"]["plan"], "pro");
    Ok(())
}

#[cfg(unix)]
#[test]
fn partial_empty_and_malformed_probes_are_not_fresh() -> Result<()> {
    for (mode, state, expected) in [
        ("partial", "partial", "account/usage/read:method_failed"),
        ("empty", "unavailable", "quota_unavailable"),
        ("bad", "unavailable", "probe_unavailable"),
        ("oversize", "partial", "account/usage/read:oversized_frame"),
    ] {
        let root = sandbox()?;
        let home = root.path().canonicalize()?;
        let result = run(&home, mode)?;
        assert_eq!(result["probe"]["probe_status"], state, "{mode}");
        let db = usage_ledger::open_reader(&home.join("ledger"))?;
        let diagnostic: String =
            db.query_row("select diagnostics from quota_reads", [], |r| r.get(0))?;
        assert_eq!(diagnostic, expected);
        for file in ["ledger", "ledger-wal"] {
            if let Ok(bytes) = fs::read(home.join(file)) {
                assert!(!bytes.windows(6).any(|w| w == b"SECRET"));
            }
        }
    }
    Ok(())
}
