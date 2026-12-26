//! Exercise the real command boundary without resolving the test runner's home.
#![cfg(feature = "managed-export")]
use anyhow::Result;
use std::process::Command;

const REQUEST: [&str; 3] = ["export", "--saved", "--gzip"];

#[test]
fn only_the_fixed_request_is_recognized_and_selectors_always_fail_closed() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let reject = |args: &[&str], selector: Option<&str>| -> Result<()> {
        let mut child = Command::new(env!("CARGO_BIN_EXE_codex-usage-export"));
        child
            .env_clear()
            .current_dir(root)
            .env("HOME", root)
            .env("USERPROFILE", root)
            .args(args);
        if let Some(name) = selector {
            child.env(name, root);
        }
        let out = child.output()?;
        assert_eq!(out.status.code(), Some(1));
        assert!(out.stdout.is_empty());
        assert_eq!(out.stderr, b"cannot export saved capture\n");
        assert!(root.read_dir()?.next().is_none());
        Ok(())
    };
    for args in [
        &[][..],
        &["--help"],
        &["export", "--identities"],
        &["export", "--saved"],
        &["export", "--gzip", "--saved"],
        &["export", "--saved", "--gzip", "--gzip"],
        &["export", "--saved", "--gzip", "--database", "SECRET"],
        &["merge", "SECRET", "all"],
    ] {
        reject(args, None)?;
    }
    for name in [
        usage_profile::PROFILE,
        usage_profile::TEMP,
        "CODEX_HOME",
        "CODEX_CLI_PATH",
        "CODEX_USAGE_DATA_DIR",
        "CODEX_USAGE_LEDGER_PATH",
    ] {
        reject(&REQUEST, Some(name))?;
    }
    Ok(())
}
