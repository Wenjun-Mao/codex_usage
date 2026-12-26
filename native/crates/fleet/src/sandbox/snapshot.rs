//! A dashboard reader may hold the old end of a WAL while this copy starts.
//! Only SQLite touches the source database; never copy or lock its sidecars.
use super::{Sandbox, inspect};
use anyhow::{Result, ensure};
use rusqlite::{
    Connection, OpenFlags, OptionalExtension,
    backup::{Backup, StepResult},
};
use std::{
    os::unix::fs::MetadataExt,
    path::Path,
    time::{Duration, Instant},
};
use tempfile::TempDir;
use usage_ledger::{FleetDraft, file_identity, revision};

pub(crate) struct Snapshot {
    identity: String,
    revision: i64,
    audio: String,
}

fn identity(path: &Path) -> Result<String> {
    let meta = inspect(path, false)?;
    ensure!(
        path.canonicalize()?.as_os_str() == path.as_os_str(),
        "noncanonical snapshot"
    );
    Ok(format!("{}:{}", meta.dev(), meta.ino()))
}

impl Sandbox {
    pub(crate) fn snapshot(&self, source: &Path, temp: &TempDir) -> Result<(FleetDraft, Snapshot)> {
        let source = self.file(source)?;
        let id = identity(&source)?;
        let mut reader = usage_ledger::open_reader(&source)?;
        let tx = reader.transaction()?;
        let snapshot = Snapshot {
            identity: id,
            revision: revision(&tx)?,
            audio: crate::audio_stamp(&tx)?,
        };
        let check_source = || -> Result<()> {
            ensure!(
                file_identity(&tx)? == snapshot.identity
                    && identity(&self.file(&source)?)? == snapshot.identity,
                "snapshot changed"
            );
            Ok(())
        };
        check_source()?;
        check_adoption(&tx, snapshot.revision)?;
        // FleetDraft exclusively creates and holds the empty file throughout
        // the callback, then seals its descriptor's stamp for admission.
        let draft = FleetDraft::copy(temp.path(), false, |_, _| {
            let destination = self.file(&temp.path().join(crate::LEDGER))?;
            backup(&tx, &destination)
        })?;
        check_source()?;
        tx.rollback()?;
        Ok((draft, snapshot))
    }
}

impl Snapshot {
    pub(crate) fn verify(self, tx: &Connection) -> Result<()> {
        ensure!(
            self.identity != file_identity(tx)?
                && self.revision == revision(tx)?
                && self.audio == crate::audio_stamp(tx)?,
            "snapshot copy mismatch"
        );
        Ok(())
    }
}

fn check_adoption(db: &Connection, revision: i64) -> Result<()> {
    // The ledger validates the canonical binding, UUID version and guards.
    // The private merge additionally constrains the original inode and epoch.
    let row = db
        .query_row(
            "select json_extract(value,'$.identity'), json_extract(value,'$.initial_revision'),
                    json_extract(value,'$.adoption')
             from ledger_meta where key='native_v3_adopted'",
            [],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                ))
            },
        )
        .optional()?;
    if let Some((id, initial, adoption)) = row {
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit());
        // The UUID has already parsed. Python UUID.version additionally
        // requires the RFC variant (high bits 10 in the ninth byte).
        let variant = adoption
            .strip_prefix("urn:uuid:")
            .unwrap_or(&adoption)
            .bytes()
            .filter(u8::is_ascii_hexdigit)
            .nth(16);
        ensure!(
            id.split_once(':')
                .is_some_and(|(dev, ino)| digits(dev) && digits(ino))
                && (0..=revision).contains(&initial)
                && matches!(variant, Some(b'8' | b'9' | b'a' | b'A' | b'b' | b'B')),
            "inconsistent adoption"
        );
    }
    Ok(())
}

fn backup(source: &Connection, destination: &Path) -> Result<()> {
    let empty = identity(destination)?;
    ensure!(inspect(destination, false)?.len() == 0, "nonempty draft");
    let mut writer = Connection::open_with_flags(
        destination,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_NOFOLLOW
            | OpenFlags::SQLITE_OPEN_PRIVATE_CACHE,
    )?;
    ensure!(file_identity(&writer)? == empty, "draft replaced");
    writer.execute_batch("pragma trusted_schema=off; pragma synchronous=full;")?;
    let deadline = Instant::now() + Duration::from_secs(60);
    {
        let copy = Backup::new(source, &mut writer)?;
        loop {
            ensure!(Instant::now() < deadline, "snapshot backup timeout");
            match copy.step(4096)? {
                StepResult::Done => break,
                StepResult::More => (),
                StepResult::Busy | StepResult::Locked => {
                    std::thread::sleep(Duration::from_millis(20))
                }
                _ => anyhow::bail!("unexpected backup state"),
            }
        }
    }
    ensure!(file_identity(&writer)? == empty, "draft changed");
    writer.close().map_err(|(_, error)| error)?;
    Ok(())
}
