//! Read one committed capture from a previously initialized profile. A peer
//! must not be able to choose a filename or cause the collector to run.
use crate::{projection, wire};
use anyhow::{Context, Result, ensure};
use flate2::{Compression, GzBuilder};
use rusqlite::Connection;
use serde::Serialize;
use std::io::{self, Write};

const LIMIT: usize = 48 * 1024 * 1024;

fn read() -> Result<wire::Export> {
    let profile = usage_profile::Sandbox::explicit()?.context("missing native profile")?;
    let home = profile.root().join(".codex");
    let path = home.join(".codex-usage/usage-ledger.sqlite3");
    profile.profile(&home)?;
    profile.require(&path)?;
    let mut db = usage_ledger::open_reader(&path)?;
    db.execute_batch("pragma temp_store=memory;")?;
    let tx = db.transaction()?;
    let id = usage_ledger::file_identity(&tx)?;
    let export = capture(&tx)?;
    profile.require(&path)?;
    ensure!(usage_ledger::file_identity(&tx)? == id, "ledger changed");
    tx.commit()?;
    Ok(export)
}

pub(super) fn capture(db: &Connection) -> Result<wire::Export> {
    projection::check_db(db)?;
    let export = projection::export(db)?;
    ensure!(
        export
            .capture
            .as_ref()
            .is_some_and(|(_, state)| state == "success"),
        "no successful latest capture"
    );
    Ok(export)
}

// Enforce the host's *uncompressed* limit before writing a valid gzip
// trailer. Never send a partial response when a local check fails.
struct Limited<W> {
    inner: W,
    remaining: usize,
}

impl<W: Write> Write for Limited<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.len() > self.remaining {
            return Err(io::Error::other("fleet export exceeds transport ceiling"));
        }
        let n = self.inner.write(buf)?;
        self.remaining -= n;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

fn packet(data: &impl Serialize, limit: usize) -> Result<Vec<u8>> {
    let mut stream = Limited {
        inner: GzBuilder::new()
            .mtime(0)
            .write(Vec::new(), Compression::new(3)),
        remaining: limit,
    };
    {
        let mut writer = io::BufWriter::new(&mut stream);
        data.serialize(&mut serde_json::Serializer::with_formatter(
            &mut writer,
            wire::Ascii(false),
        ))?;
        writer.flush()?;
    }
    let bytes = stream.inner.finish()?;
    ensure!(bytes.len() <= limit, "compressed export too large");
    Ok(bytes)
}

pub(super) fn send() -> Result<i32> {
    send_with(read)
}

pub(super) fn send_with(read: impl FnOnce() -> Result<wire::Export>) -> Result<i32> {
    // Don't hold the WAL snapshot while encoding or waiting for a pipe.
    let bytes = read()
        .and_then(encode)
        .map_err(|_| anyhow::anyhow!("cannot export saved capture"))?;
    let mut out = io::stdout().lock();
    out.write_all(&bytes)?;
    out.flush()?;
    Ok(0)
}

pub(super) fn encode(export: wire::Export) -> Result<Vec<u8>> {
    packet(&export, LIMIT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standalone_saved_still_requires_its_explicit_profile() -> Result<()> {
        use std::{env, process::Command};
        use usage_profile::{PROFILE, TEMP};

        const CHILD: &str = "FLEET_TEST_STANDALONE_SELECTOR";
        if let Some(mode) = env::var_os(CHILD) {
            assert_eq!(read().is_ok(), mode == "explicit");
            return Ok(());
        }
        let temp = tempfile::tempdir()?;
        let root = usage_profile::canonical(temp.path())?.join("profile");
        usage_profile::initialize(&root)?;
        let state = root.join(".codex/.codex-usage");
        std::fs::create_dir(&state)?;
        let lock = usage_ledger::CollectorLock::try_acquire(&state)?.context("busy test ledger")?;
        let (db, _refresh) = lock.startup()?;
        db.execute_batch(
            "insert into capture_runs (request_kind,started_at,completed_at,outcome,ledger_revision,stats_json,error)
             values ('test','2026-12-01','2026-12-01','success',0,'{}','')",
        )?;
        for mode in ["explicit", "none", "sandbox", "conflict"] {
            let mut cmd = Command::new(env::current_exe()?);
            cmd.env_clear()
                .args(["--exact", std::thread::current().name().unwrap()])
                .env(CHILD, mode)
                .env("HOME", &root)
                .env("USERPROFILE", &root);
            if matches!(mode, "explicit" | "conflict") {
                cmd.env(PROFILE, &root);
            }
            if matches!(mode, "sandbox" | "conflict") {
                cmd.env(TEMP, &root);
            }
            let out = cmd.output()?;
            assert!(
                out.status.success() && String::from_utf8_lossy(&out.stdout).contains("1 passed"),
                "{mode}: {out:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn both_limits_are_inclusive() -> Result<()> {
        let data = "x".repeat(128);
        assert!(packet(&data, 129).is_err()); // JSON quotes count.
        assert_eq!(packet(&data, 130)?, packet(&data, LIMIT)?);
        let size = packet(&false, LIMIT)?.len();
        assert!(size > 5 && packet(&false, size - 1).is_err());
        assert_eq!(packet(&false, size)?.len(), size);
        Ok(())
    }
}
