//! Read one committed capture from a previously initialized profile. A peer
//! must not be able to choose a filename or cause the collector to run.
use crate::{projection, wire};
use anyhow::{Context, Result, ensure};
use flate2::{Compression, GzBuilder};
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
    projection::check_db(&tx)?;
    let id = usage_ledger::file_identity(&tx)?;
    let export = projection::export(&tx)?;
    ensure!(
        export
            .capture
            .as_ref()
            .is_some_and(|(_, state)| state == "success"),
        "no successful latest capture"
    );
    profile.require(&path)?;
    ensure!(usage_ledger::file_identity(&tx)? == id, "ledger changed");
    tx.commit()?;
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
    // Don't hold the WAL snapshot while encoding or waiting for a pipe.
    let bytes = read()
        .and_then(|export| packet(&export, LIMIT))
        .map_err(|_| anyhow::anyhow!("cannot export saved capture"))?;
    let mut out = io::stdout().lock();
    out.write_all(&bytes)?;
    out.flush()?;
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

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
