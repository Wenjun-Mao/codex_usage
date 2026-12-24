//! Private fleet staging only. There is deliberately no constructor taking an
//! existing destination or an open connection. The capability belongs to the
//! files we created, not to a directory name or a copied adoption record.
use super::{Binding, contract, receipt};
use crate::{connect, file_identity, privacy, schema, schema::Catalog, tracking};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, TransactionBehavior};
use std::{
    fs::Metadata,
    io::Write,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

#[derive(PartialEq, Eq)]
struct Stamp {
    id: String,
    size: u64,
    change: (i64, i64),
    modified: (i64, i64),
}

impl From<Metadata> for Stamp {
    fn from(m: Metadata) -> Self {
        Self {
            id: format!("{}:{}", m.dev(), m.ino()),
            size: m.len(),
            change: (m.ctime(), m.ctime_nsec()),
            modified: (m.mtime(), m.mtime_nsec()),
        }
    }
}

pub struct FleetDraft {
    path: PathBuf,
    main: Stamp,
    wal: Option<Stamp>,
}

impl FleetDraft {
    /// The sandbox owns source/sidecar stamp verification; it can stream bytes
    /// into this new private directory but cannot nominate a file for writing.
    pub fn copy(
        temp: &Path,
        has_wal: bool,
        mut copy: impl FnMut(&str, &mut dyn Write) -> Result<()>,
    ) -> Result<Self> {
        let dir = privacy::inspect(temp, true)?.context("missing fleet stage")?;
        ensure!(
            dir.mode() & 0o077 == 0
                && temp.canonicalize()? == temp
                && temp
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with(".fleet-")),
            "expected a private fleet stage"
        );
        let parent = temp.join(".codex-usage");
        privacy::mkdir(&parent, false)?;
        let path = parent.join("usage-ledger.sqlite3");
        let mut fill = |suffix| -> Result<Stamp> {
            let mut file = privacy::create(&privacy::sidecar(&path, suffix), true)?;
            copy(suffix, &mut file)?;
            Ok(file.metadata()?.into())
        };
        let main = fill("")?;
        let wal = has_wal.then(|| fill("-wal")).transpose()?;
        Ok(Self { path, main, wal })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn check(&self) -> Result<()> {
        ensure!(
            self.path.canonicalize()? == self.path
                && privacy::inspect(&self.path, false)?
                    .map(Stamp::from)
                    .as_ref()
                    == Some(&self.main)
                && privacy::inspect(&privacy::sidecar(&self.path, "-wal"), false)?.map(Stamp::from)
                    == self.wal
                && privacy::inspect(&privacy::sidecar(&self.path, "-shm"), false)?.is_none()
                && privacy::inspect(&privacy::sidecar(&self.path, "-journal"), false)?.is_none()
                && receipt::external(&self.path)?.is_none(),
            "fleet staging files changed"
        );
        Ok(())
    }

    /// Consume the capability. An overlap (None) or failure rolls back. The
    /// published copy retains every original guard and no native function.
    pub fn merge<T>(
        self,
        apply: impl FnOnce(&Connection) -> Result<Option<T>>,
    ) -> Result<Option<T>> {
        self.check()?;
        let mut db = connect(&self.path, true)?;
        ensure!(file_identity(&db)? == self.main.id, "fleet copy replaced");
        db.execute_batch("pragma synchronous=full; pragma temp_store=memory;")?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if self.main.size == 0 {
            ensure!(
                self.wal.is_none() && Catalog::read(&tx)?.version(&tx)? == 0,
                "invalid empty stage"
            );
            schema::fresh(&tx)?;
        }
        let catalog = Catalog::read(&tx)?;
        catalog.validate(&tx)?;
        let adopted = contract::adopted(&tx, &catalog)?;
        if adopted {
            let (key, raw) = receipt::stored(&tx)?.context("missing fleet source adoption")?;
            ensure!(
                key == contract::ACTIVE && Binding::parse(&raw)?.detached(&tx)?,
                "not a detached copy of a completed adoption"
            );
            contract::authorize(&tx, || true)?;
            crate::audio::attach(&tx)?;
        }
        tracking::prepare(&tx, &catalog)?;
        let Some(result) = apply(&tx)? else {
            return Ok(None);
        };
        if adopted {
            tx.remove_function(contract::FUNCTION, 0)?;
        }
        ensure!(
            !tx.is_autocommit() && file_identity(&tx)? == self.main.id,
            "fleet transaction changed"
        );
        Catalog::read(&tx)?.validate(&tx)?;
        tx.commit()?;
        let mode: String = db.query_row("pragma journal_mode=delete", [], |r| r.get(0))?;
        ensure!(mode == "delete", "snapshot seal failed");
        let check: String = db.query_row("pragma quick_check", [], |r| r.get(0))?;
        ensure!(
            check == "ok" && file_identity(&db)? == self.main.id,
            "snapshot verification failed"
        );
        db.close().map_err(|(_, e)| e)?;
        Ok(Some(result))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CollectorLock, open_writer};
    use std::{fs, os::unix::fs::PermissionsExt};

    #[test]
    fn a_name_alone_never_authorizes_a_replacement_live_ledger_or_recovery_file() -> Result<()> {
        let root = tempfile::tempdir()?;
        let root = root.path().canonicalize()?;
        let stage = root.join(".fleet-test");
        fs::create_dir(&stage)?;
        fs::set_permissions(&stage, fs::Permissions::from_mode(0o700))?;
        let source = root.join(".codex-usage/usage-ledger.sqlite3");
        drop(open_writer(&source)?);
        let lock = CollectorLock::try_acquire(source.parent().unwrap())?.unwrap();
        drop(lock.startup_managed()?);
        drop(lock);
        let saved = source
            .parent()
            .unwrap()
            .read_dir()?
            .map(|p| p.unwrap().path().join("ledger.sqlite3"))
            .find(|p| p.is_file())
            .unwrap();
        let bytes = fs::read(&source)?;
        let original = fs::read(&saved)?;
        let copy = |dir: &Path| FleetDraft::copy(dir, false, |_, out| Ok(out.write_all(&bytes)?));
        assert!(copy(&root).is_err());
        let draft = copy(&stage)?;
        assert!(copy(&stage).is_err());
        let path = draft.path().to_owned();
        fs::rename(&path, stage.join("moved"))?;
        fs::copy(&source, &path)?;
        assert!(
            draft
                .merge::<()>(|_| panic!("must reject replacement"))
                .is_err()
        );
        assert_eq!(fs::read(&path)?, bytes);
        for file in [&source, &saved] {
            let other = tempfile::Builder::new()
                .prefix(".fleet-")
                .permissions(fs::Permissions::from_mode(0o700))
                .tempdir_in(&root)?;
            let draft = copy(other.path())?;
            fs::remove_file(draft.path())?;
            fs::hard_link(file, draft.path())?;
            assert!(draft.merge::<()>(|_| panic!("must reject link")).is_err());
        }
        assert_eq!(fs::read(saved)?, original);
        assert_eq!(fs::read(source)?, bytes);
        Ok(())
    }
}
