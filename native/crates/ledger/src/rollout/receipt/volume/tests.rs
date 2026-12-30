use super::*;
use crate::rollout::receipt::{Binding, external};
use crate::{
    CollectorLock, ROLLOUT_RECEIPT, open_reader, open_writer, revision, verify_managed_reader,
};
use std::{fs, path::PathBuf};

struct Fixture {
    _root: tempfile::TempDir,
    path: PathBuf,
}

impl Fixture {
    fn new() -> Result<Self> {
        let root = tempfile::tempdir()?;
        let dir = root.path().canonicalize()?.join(".codex-usage");
        privacy::mkdir(&dir, false)?;
        let path = dir.join("usage-ledger.sqlite3");
        Ok(Self { _root: root, path })
    }

    fn owner(&self) -> Result<CollectorLock> {
        CollectorLock::try_acquire(self.path.parent().unwrap())?.context("fixture busy")
    }

    fn reader(&self) -> Result<()> {
        let db = open_reader(&self.path)?;
        let tx = db.unchecked_transaction()?;
        verify_managed_reader(&tx, &self.path)
    }

    fn raw(&self) -> Result<String> {
        external(&self.path)?.context("missing fixture receipt")
    }

    // Model a prior mount in the two synthetic receipts, leaving the real
    // SQLite handle and the volume lookup in production code untouched.
    fn prior_mount(&self, db: &Connection) -> Result<String> {
        let actual = file_identity(db)?;
        let mut binding = Binding::parse(&self.raw()?)?;
        let meta = self.path.metadata()?;
        binding.identity = format!("{}:{}", meta.dev() + 1, meta.ino());
        let raw = binding.encoded()?;
        let pin = fingerprint(db, &actual, &raw)?.context("expected APFS test volume")?;
        db.execute(
            "update ledger_meta set value=? where key='native_v3_adopted'",
            [&raw],
        )?;
        assert_eq!(
            db.execute("update ledger_meta set value=? where key=?", [&pin, KEY])?,
            1
        );
        fs::write(self.path.with_file_name(ROLLOUT_RECEIPT), &raw)?;
        assert!(!binding.detached(db)?);
        Ok(raw)
    }

    fn refuses(&self) -> Result<()> {
        let before = self.raw()?;
        assert!(self.reader().is_err());
        assert!(self.owner()?.startup_managed().is_err());
        assert_eq!(self.raw()?, before);
        Ok(())
    }
}

#[test]
fn existing_receipt_enrolls_only_under_a_matching_writer() -> Result<()> {
    let f = Fixture::new()?;
    let original = {
        let owner = f.owner()?;
        let (db, _lock) = owner.startup_managed()?;
        let pin = saved(&db)?.context("missing APFS pin")?;
        db.execute("delete from ledger_meta where key=?", [KEY])?;
        pin
    };
    let raw = f.raw()?;
    f.reader()?;
    assert_eq!(saved(&open_reader(&f.path)?)?, None);
    let owner = f.owner()?;
    let (db, _lock) = owner.startup_managed()?;
    assert_eq!(saved(&db)?, Some(original));
    assert_eq!(f.raw()?, raw);
    assert_eq!(revision(&db)?, 0);
    Ok(())
}

#[test]
fn remount_preserves_the_original_receipts_and_does_not_authorize_detached_work() -> Result<()> {
    for prior in [false, true] {
        let f = Fixture::new()?;
        if prior {
            drop(open_writer(&f.path)?);
        }
        let (raw, pin) = {
            let owner = f.owner()?;
            let (db, _lock) = owner.startup_managed()?;
            (f.prior_mount(&db)?, saved(&db)?)
        };
        f.reader()?;
        assert!(open_writer(&f.path).is_err());
        let owner = f.owner()?;
        let (db, _lock) = owner.startup_managed()?;
        assert_eq!(saved(&db)?, pin);
        assert_eq!(f.raw()?, raw);
        assert_eq!(revision(&db)?, 0);
        f.reader()?;
    }
    Ok(())
}

#[test]
fn remount_never_repairs_an_active_directory_receipt_or_unfences_the_file() -> Result<()> {
    let f = Fixture::new()?;
    let raw = {
        let owner = f.owner()?;
        let (db, _lock) = owner.startup_managed()?;
        f.prior_mount(&db)?
    };
    let marker = f.path.with_file_name(ROLLOUT_RECEIPT);
    let moved = marker.with_extension("away");
    fs::rename(&marker, &moved)?;
    assert!(f.reader().is_err());
    assert!(f.owner()?.startup_managed().is_err());
    assert!(open_writer(&f.path).is_err());
    assert!(!marker.exists());
    fs::rename(&moved, &marker)?;
    fs::write(&marker, "wrong")?;
    f.refuses()?;
    fs::write(&marker, raw)?;
    f.reader()?;
    Ok(())
}

#[test]
fn missing_or_corrupt_pin_never_authorizes_a_new_mount() -> Result<()> {
    for damage in ["missing", "truncated", "blob", "mismatch", "receipt"] {
        let f = Fixture::new()?;
        {
            let owner = f.owner()?;
            let (db, _lock) = owner.startup_managed()?;
            let raw = f.prior_mount(&db)?;
            match damage {
                "missing" => db.execute("delete from ledger_meta where key=?", [KEY])?,
                "truncated" => {
                    db.execute("update ledger_meta set value='bad' where key=?", [KEY])?
                }
                "blob" => db.execute(
                    "update ledger_meta set value=cast(value as blob) where key=?",
                    [KEY],
                )?,
                "mismatch" => db.execute(
                    "update ledger_meta set value=lower(hex(zeroblob(32))) where key=?",
                    [KEY],
                )?,
                _ => {
                    let mut other = Binding::parse(&raw)?;
                    other.adoption = uuid::Uuid::new_v4().to_string();
                    fs::write(f.path.with_file_name(ROLLOUT_RECEIPT), other.encoded()?)?;
                    db.execute(
                        "update ledger_meta set value=? where key='native_v3_adopted'",
                        [other.encoded()?],
                    )?
                }
            };
        }
        f.refuses()?;
        assert!(open_writer(&f.path).is_err());
    }
    Ok(())
}

#[test]
fn matching_device_and_inode_still_require_the_original_volume_and_birth_time() -> Result<()> {
    for change in ["volume", "birth", "inode"] {
        let f = Fixture::new()?;
        {
            let owner = f.owner()?;
            let (db, _lock) = owner.startup_managed()?;
            let m = f.path.metadata()?;
            let mut volume = apfs::uuid(&f.path, m.dev())?.context("expected APFS test volume")?;
            let mut birth = m.created()?.duration_since(UNIX_EPOCH)?.as_nanos();
            let mut ino = m.ino();
            match change {
                "volume" => volume[0] ^= 1,
                "birth" => birth += 1,
                _ => ino += 1,
            }
            let wrong = seal(volume, ino, birth, &f.raw()?);
            db.execute(
                "update ledger_meta set value=? where key=?",
                [wrong.as_str(), KEY],
            )?;
        }
        f.refuses()?;
    }
    Ok(())
}

#[test]
fn pending_remount_requires_unchanged_evidence_before_activation() -> Result<()> {
    let f = Fixture::new()?;
    let raw = {
        let owner = f.owner()?;
        let (db, _lock) = owner.startup_managed()?;
        let raw = f.prior_mount(&db)?;
        db.execute(
            "update ledger_meta set key='native_v3_pending' where key='native_v3_adopted'",
            [],
        )?;
        fs::remove_file(f.path.with_file_name(ROLLOUT_RECEIPT))?;
        raw
    };
    assert!(f.reader().is_err());
    drop(f.owner()?.startup_managed()?);
    f.reader()?;
    assert_eq!(f.raw()?, raw);
    Ok(())
}
