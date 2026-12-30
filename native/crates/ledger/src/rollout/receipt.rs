use super::contract::{ACTIVE, PENDING};
use crate::{file_identity, privacy, revision, snapshot::Stamp};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::{fs, io::Write, path::Path, sync::Arc};
use uuid::Uuid;

#[cfg(target_os = "macos")]
mod volume;

pub const ROLLOUT_RECEIPT: &str = "usage-ledger.sqlite3.native-v3.json";
const LIMIT: u32 = 4096;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
enum Origin {
    Fresh,
    Snapshot(Stamp),
}

/// The database and directory must agree, even if a different valid ledger
/// is copied over the original name. No relative or user-supplied source path.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Binding {
    version: u8,
    adoption: String,
    identity: String,
    initial_revision: i64,
    origin: Origin,
}

pub(super) fn external(path: &Path) -> Result<Option<String>> {
    let receipt = path.with_file_name(ROLLOUT_RECEIPT);
    let Some(metadata) = privacy::inspect(&receipt, false)? else {
        return Ok(None);
    };
    ensure!(
        metadata.len() <= u64::from(LIMIT),
        "oversized native adoption receipt"
    );
    Ok(Some(fs::read_to_string(receipt)?))
}

pub(super) fn stored(db: &Connection) -> Result<Option<(String, String)>> {
    Ok(db
        .query_row(
            "select key, value from main.ledger_meta where key in (?1,?2)
             and typeof(value)='text' and length(cast(value as blob))<=?3",
            rusqlite::params![PENDING, ACTIVE, LIMIT],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?)
}

impl Binding {
    pub(super) fn new(identity: String, initial_revision: i64, stamp: Option<Stamp>) -> Self {
        Self {
            version: 1,
            adoption: Uuid::new_v4().to_string(),
            identity,
            initial_revision,
            origin: stamp.map_or(Origin::Fresh, Origin::Snapshot),
        }
    }

    pub(super) fn parse(raw: &str) -> Result<Self> {
        let value: Self = serde_json::from_str(raw)?;
        ensure!(
            value.version == 1
                && Uuid::parse_str(&value.adoption)?.get_version_num() == 4
                && value.initial_revision >= 0
                && (value.initial_revision == 0 || !matches!(value.origin, Origin::Fresh))
                && value.encoded()? == raw,
            "invalid native adoption receipt"
        );
        Ok(value)
    }

    pub(super) fn encoded(&self) -> Result<String> {
        Ok(serde_json::to_string(self)?)
    }

    pub(super) fn detached(&self, db: &Connection) -> Result<bool> {
        let opened = file_identity(db)?;
        // A remounted original must never qualify as a disposable fleet or
        // report copy, even if its directory receipt or volume pin is missing.
        #[cfg(target_os = "macos")]
        if volume::same_number(&self.identity, &opened)? {
            return Ok(false);
        }
        Ok(self.identity != opened)
    }

    #[cfg(target_os = "macos")]
    pub(super) fn pin_volume(&self, tx: &rusqlite::Transaction<'_>) -> Result<()> {
        volume::enroll(tx, &self.identity, &self.encoded()?)
    }

    pub(super) fn authorize(self: &Arc<Self>, db: &Connection) -> Result<()> {
        let owner = Arc::downgrade(self);
        super::contract::authorize(db, move || owner.strong_count() != 0)
    }

    pub(super) fn check(
        &self,
        db: &Connection,
        path: &Path,
        pending: bool,
        hash_contents: bool,
    ) -> Result<()> {
        let raw = self.encoded()?;
        #[cfg(target_os = "macos")]
        let matches = volume::matches(db, &self.identity, &raw)?;
        #[cfg(not(target_os = "macos"))]
        let matches = file_identity(db)? == self.identity;
        ensure!(matches, "adopted ledger replaced");
        let key = if pending { PENDING } else { ACTIVE };
        let current = revision(db)?;
        ensure!(
            stored(db)? == Some((key.to_string(), raw.clone()))
                && current >= self.initial_revision
                && (!pending || current == self.initial_revision),
            "native ledger adoption changed"
        );
        match external(path)? {
            Some(value) => ensure!(value == raw, "wrong native adoption receipt"),
            None => ensure!(pending, "missing native adoption receipt"),
        }
        if let Origin::Snapshot(stamp) = &self.origin {
            stamp
                .check(path, self.initial_revision, hash_contents)
                .context("cannot verify the pre-upgrade recovery snapshot")?;
        }
        Ok(())
    }

    /// No replacement, including on retry. A pending transaction may be
    /// completed only with the exact original receipt, never a new backup.
    pub(super) fn publish(&self, path: &Path) -> Result<()> {
        let raw = self.encoded()?;
        if let Some(old) = external(path)? {
            ensure!(old == raw, "wrong native adoption receipt");
        } else {
            let receipt = path.with_file_name(ROLLOUT_RECEIPT);
            let temp = path.with_file_name(format!(".adoption-{}.tmp", Uuid::new_v4()));
            let mut file = privacy::create(&temp, true)?;
            file.write_all(raw.as_bytes())?;
            file.sync_all()?;
            drop(file);
            privacy::publish_new(&temp, &receipt)?;
        }
        #[cfg(unix)]
        fs::File::open(path.parent().unwrap())?.sync_all()?;
        ensure!(
            external(path)?.as_deref() == Some(&raw),
            "native adoption receipt changed during publication"
        );
        Ok(())
    }
}
