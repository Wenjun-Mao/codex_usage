//! On local APFS, st_dev can change after reboot. Keep the v1 receipt and
//! the open-handle checks intact; only a previously enrolled file may move
//! to a different device number. Never derive authority from an inode alone.
use crate::{file_identity, privacy};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, Transaction};
use sha2::{Digest, Sha256};
use std::{os::unix::fs::MetadataExt, path::Path, time::UNIX_EPOCH};

mod apfs;
#[cfg(test)]
mod tests;

// Separate from native_v3_*: there is still precisely one pending/active
// adoption. This row shares the ledger_meta writer fence and reset lifecycle.
const KEY: &str = "macos_apfs_identity_v1";

fn saved(db: &Connection) -> Result<Option<String>> {
    // A malformed value must fail, not look like a pre-upgrade ledger.
    Ok(db
        .query_row(
            "select case when typeof(value)='text' and length(cast(value as blob))=64
                 then value end from main.ledger_meta where key=?1",
            [KEY],
            |r| r.get(0),
        )
        .optional()?)
}

fn number(id: &str) -> Result<u64> {
    let (device, inode) = id.split_once(':').context("invalid ledger identity")?;
    let (device, inode) = (device.parse::<u64>()?, inode.parse::<u64>()?);
    ensure!(
        inode != 0 && id == format!("{device}:{inode}"),
        "invalid ledger identity"
    );
    Ok(inode)
}

pub(super) fn same_number(bound: &str, opened: &str) -> Result<bool> {
    Ok(number(bound)? == number(opened)?)
}

fn fingerprint(db: &Connection, opened: &str, raw: &str) -> Result<Option<String>> {
    let path = Path::new(db.path().context("missing ledger path")?);
    let file = privacy::inspect(path, false)?.context("missing ledger")?;
    ensure!(
        opened == format!("{}:{}", file.dev(), file.ino()),
        "ledger changed"
    );
    let Some(volume) = apfs::uuid(path, file.dev())? else {
        return Ok(None);
    };
    let birth = file.created()?.duration_since(UNIX_EPOCH)?;
    ensure!(
        !birth.is_zero() && file_identity(db)? == opened,
        "ledger changed"
    );
    Ok(Some(seal(volume, file.ino(), birth.as_nanos(), raw)))
}

// Do not export a reusable machine identifier in detached report copies.
// Include the exact canonical receipt, not just its adoption UUID.
fn seal(volume: [u8; 16], inode: u64, birth_nanos: u128, raw: &str) -> String {
    let hash = Sha256::new()
        .chain_update(b"codex-usage/apfs/v1\0")
        .chain_update(volume)
        .chain_update(inode.to_be_bytes())
        .chain_update(birth_nanos.to_be_bytes())
        .chain_update(raw.as_bytes())
        .finalize();
    format!("{hash:x}")
}

pub(super) fn enroll(tx: &Transaction<'_>, bound: &str, raw: &str) -> Result<()> {
    if saved(tx)?.is_some() {
        return Ok(());
    }
    let opened = file_identity(tx)?;
    ensure!(opened == bound, "adopted ledger replaced");
    if let Some(pin) = fingerprint(tx, &opened, raw)? {
        ensure!(
            tx.execute(
                "insert into main.ledger_meta(key,value) values (?1,?2)",
                [KEY, &pin]
            )? == 1,
            "could not pin ledger volume"
        );
    }
    Ok(())
}

pub(super) fn matches(db: &Connection, bound: &str, raw: &str) -> Result<bool> {
    let opened = file_identity(db)?;
    let Some(pin) = saved(db)? else {
        return Ok(opened == bound);
    };
    // Check the pin even when this boot reused the original device number.
    Ok(same_number(bound, &opened)? && fingerprint(db, &opened, raw)? == Some(pin))
}
