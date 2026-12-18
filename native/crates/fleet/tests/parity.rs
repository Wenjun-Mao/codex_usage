//! cargo test -p usage-fleet --test parity -- --ignored
#![cfg(any(target_os = "macos", target_os = "linux"))]
mod common;
use anyhow::Result;
use common::*;
use std::{fs::File, process::Command};

#[test]
#[ignore = "requires the private Python reference sources and system python3"]
fn python_projection_and_import() -> Result<()> {
    isolated(|dir| {
        let local = stage(dir)?;
        for host in ["remote-a", "remote-b"] {
            usage_fleet::write_export(
                &dir.join(format!("input-{host}")).join(LEDGER),
                true,
                false,
                File::create(dir.join(format!("{host}.ids")))?,
            )?;
            usage_fleet::merge(dir, host, None)?;
        }
        usage_fleet::merge(dir, "all", Some(&local))?;
        // The system SQLite read-only URI cannot initialize WAL sidecars.
        for name in ["input-remote-a", "input-remote-b", "local"] {
            let db = usage_ledger::open_writer(&dir.join(name).join(LEDGER))?;
            db.execute_batch("pragma journal_mode=delete")?;
        }
        let output = Command::new("python3")
            .args(["-I", "-B", "-S", "tests/oracle.py"])
            .arg(dir)
            .output()?;
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(output.stdout, b"verified\n");
        Ok(())
    })
}
