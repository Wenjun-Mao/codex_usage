//! One-way production handoff. Under the collector, refresh and physical
//! locks, commit the writer fence together with the pre-upgrade evidence.
//! Only a second, short transaction marks the durable receipt active.
mod contract;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod fleet;
mod receipt;

use contract::{ACTIVE, PENDING};
pub(crate) use contract::{PREFIX, adopted};
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub use fleet::FleetDraft;
pub(crate) use receipt::Binding;
pub use receipt::ROLLOUT_RECEIPT;

use crate::{
    admission::Lease, connect, enable_wal, file_identity, maintenance, migration, privacy,
};
use crate::{schema, schema::Catalog, snapshot, tracking};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, TransactionBehavior};
use std::{path::Path, sync::Arc};

pub(crate) fn check_unmanaged(path: &Path) -> Result<()> {
    if path
        .file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case("usage-ledger.sqlite3"))
    {
        ensure!(
            privacy::inspect(&path.with_file_name(ROLLOUT_RECEIPT), false)?.is_none(),
            "adopted ledger requires its managed collector"
        );
    }
    Ok(())
}

/// A pending handoff may be resumed by startup, but cannot publish evidence.
pub(crate) fn active(db: &Connection, catalog: &Catalog) -> Result<bool> {
    if !adopted(db, catalog)? {
        return Ok(false);
    }
    let (key, raw) = receipt::stored(db)?.context("missing native adoption")?;
    ensure!(key == ACTIVE, "native adoption is pending");
    Binding::parse(&raw)?;
    Ok(true)
}

#[derive(Debug)]
struct CaptureInFlight;

impl std::fmt::Display for CaptureInFlight {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("capture still in progress")
    }
}

/// A capture commits in stages. Retry only an in-flight refusal, after the
/// reader and pinned transaction have dropped, never an I/O or identity error.
pub fn read_after_capture<T>(mut attempt: impl FnMut() -> Result<T>) -> Result<T> {
    for delay in [250, 500, 1000, 2000, 4000] {
        match attempt() {
            Err(error) if error.is::<CaptureInFlight>() => {
                std::thread::sleep(std::time::Duration::from_millis(delay));
            }
            result => return result,
        }
    }
    attempt()
}

/// A live export must come from the adopted file, not just any readable copy.
/// Validate the same evidence as collector startup without acquiring writer
/// authority, creating a receipt or rehashing a multi-gigabyte recovery file.
pub fn verify_managed_reader(db: &Connection, path: &Path) -> Result<()> {
    crate::require_engine()?;
    ensure!(
        !db.is_autocommit() && db.is_readonly("main")?,
        "expected a pinned read-only transaction"
    );
    let path = privacy::canonical(path, false)?;
    let opened = Path::new(db.path().context("missing reader path")?);
    ensure!(
        path.file_name()
            .is_some_and(|n| n == "usage-ledger.sqlite3")
            && opened.canonicalize()? == path,
        "live reader path changed"
    );
    let catalog = Catalog::read(db)?;
    catalog.validate(db)?;
    let (key, raw) = receipt::stored(db)?.context("missing native adoption")?;
    ensure!(key == ACTIVE, "native adoption is pending");
    Binding::parse(&raw)?.check(db, &path, false, false)?;
    // The most recent *completed* receipt cannot certify data committed
    // while the next capture is still running, even at the same revision.
    let pending: bool = db.query_row(
        "select coalesce((select completed_at is null or outcome='running'
         from capture_runs order by run_id desc limit 1),0)",
        [],
        |row| row.get(0),
    )?;
    if pending {
        return Err(anyhow::Error::msg(CaptureInFlight));
    }
    Ok(())
}

fn reserve(db: &Connection, path: &Path) -> Result<()> {
    // page_count includes committed WAL frames. Leave space for the live
    // file's checkpoint growth, the fence and ordinary SQLite journals too.
    let pages = u64::from(db.query_row("pragma main.page_count", [], |r| r.get::<_, u32>(0))?);
    let bytes = u64::from(db.query_row("pragma main.page_size", [], |r| r.get::<_, u32>(0))?);
    let (growth, available, _) = maintenance::reservation(db, path)?;
    let needed = pages
        .saturating_mul(bytes)
        .saturating_add(growth)
        .saturating_add(16 * 1024 * 1024);
    ensure!(
        available >= needed,
        "insufficient space for the pre-upgrade recovery snapshot: need at least {needed} bytes"
    );
    Ok(())
}

fn previous(path: &Path, identity: &str) -> Result<Option<(Binding, bool)>> {
    let db = connect(path, false)?;
    let tx = db.unchecked_transaction()?;
    ensure!(file_identity(&tx)? == identity, "startup ledger replaced");
    if !adopted(&tx, &Catalog::read(&tx)?)? {
        return Ok(None);
    }
    let (key, raw) = receipt::stored(&tx)?.context("invalid adoption record")?;
    let binding = Binding::parse(&raw)?;
    let pending = key == PENDING;
    binding.check(&tx, path, pending, true)?;
    Ok(Some((binding, pending)))
}

pub(super) fn startup(
    path: &Path,
    verify_owner: &dyn Fn() -> Result<()>,
) -> Result<(Connection, Arc<Binding>)> {
    let physical = maintenance::physical_lock(path)?.context("physical maintenance is busy")?;
    let verify = || {
        verify_owner()?;
        maintenance::verify_physical(path, &physical)
    };
    verify()?;
    let lease = Lease::acquire(path, true);
    let exists = privacy::check_files(path, false)?;
    let initial_bytes = if exists { path.metadata()?.len() } else { 0 };
    let inspected = exists.then(|| migration::inspect(path, true)).transpose()?;
    // Even a pristine header must keep its file identity. Only real ledgers
    // have adoption metadata to read or pre-upgrade facts to snapshot.
    let source = inspected.as_ref().filter(|src| src.version != 0);
    let prior = match source {
        Some(src) => previous(path, &src.identity)?,
        None => None,
    };
    ensure!(
        prior.is_some() || receipt::external(path)?.is_none(),
        "missing or replaced adopted ledger"
    );
    verify()?;
    privacy::mkdir(path.parent().unwrap(), true)?;
    if !exists {
        privacy::create(path, true)?;
    }
    privacy::check_files(path, true)?;
    let mut db = connect(path, true)?;
    let identity = file_identity(&db)?;
    if let Some(src) = &inspected {
        ensure!(identity == src.identity, "startup ledger replaced");
    }
    db.execute_batch("pragma synchronous=full")?;
    let before = migration::data_version(&db)?;
    let backup = match source {
        Some(src) if prior.is_none() => {
            reserve(&db, path)?;
            verify()?;
            Some(snapshot::backup(path, src.version)?)
        }
        _ => None,
    };
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    verify()?;
    ensure!(file_identity(&tx)? == identity, "startup ledger replaced");
    let (binding, pending) = if let Some((binding, pending)) = prior {
        Catalog::read(&tx)?.validate(&tx)?;
        binding.check(&tx, path, pending, false)?;
        let binding = Arc::new(binding);
        binding.authorize(&tx)?;
        (binding, pending)
    } else {
        ensure!(
            receipt::external(path)?.is_none(),
            "unexpected adoption receipt"
        );
        if let Some(backup) = &backup {
            migration::install(&tx, &backup.facts, before)?;
        } else {
            ensure!(
                path.metadata()?.len() == initial_bytes,
                "new ledger changed during adoption"
            );
            migration::require_pristine(&tx, path)?;
            schema::fresh(&tx)?;
        }
        let catalog = Catalog::read(&tx)?;
        ensure!(!adopted(&tx, &catalog)?, "ledger already adopted");
        catalog.validate(&tx)?;
        let binding = Arc::new(Binding::new(
            identity,
            crate::revision(&tx)?,
            backup.map(|b| b.stamp),
        ));
        binding.authorize(&tx)?;
        contract::install(&tx, &binding.encoded()?)?;
        (binding, true)
    };
    // Record continuity only under the managed writer's original adoption
    // checks, atomically with startup (including a first, pending adoption).
    #[cfg(target_os = "macos")]
    binding.pin_volume(&tx)?;
    crate::audio::attach(&tx)?;
    tracking::prepare(&tx, &Catalog::read(&tx)?)?;
    binding.check(&tx, path, pending, false)?;
    verify()?;
    tx.commit()?;
    if pending {
        verify()?;
        binding.publish(path)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        Catalog::read(&tx)?.validate(&tx)?;
        binding.check(&tx, path, true, false)?;
        ensure!(
            tx.execute(
                "update main.ledger_meta set key=?1 where key=?2",
                [ACTIVE, PENDING],
            )? == 1,
            "adoption record changed"
        );
        binding.check(&tx, path, false, false)?;
        verify()?;
        tx.commit()?;
    }
    enable_wal(&db)?;
    db.execute_batch("pragma synchronous=normal")?;
    privacy::check_files(path, true)?;
    verify()?;
    lease.attach(&db)?;
    Ok((db, binding))
}

/// The native function is never installed on a detached snapshot, a normal
/// standalone ledger or an expired collector's next open.
pub(crate) fn admit_writer(
    db: &Connection,
    path: &Path,
    binding: Option<&Arc<Binding>>,
) -> Result<()> {
    if let Some(binding) = binding {
        binding.check(db, path, false, false)?;
        binding.authorize(db)?;
        crate::audio::attach(db)?;
    } else if let Some((key, raw)) = receipt::stored(db)? {
        ensure!(
            key == ACTIVE && Binding::parse(&raw)?.detached(db)?,
            "adopted ledger requires its managed collector"
        );
        crate::audio::attach(db)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, fs};

    #[test]
    fn pristine_header_is_rechecked_after_read_only_inspection() -> Result<()> {
        for replace in [false, true] {
            let root = tempfile::tempdir()?;
            let path = root.path().canonicalize()?.join("usage-ledger.sqlite3");
            Connection::open(&path)?.execute_batch("pragma journal_mode=wal")?;
            let bytes = path.metadata()?.len();
            let checks = Cell::new(0);
            let result = startup(&path, &|| {
                checks.set(checks.get() + 1);
                // The second ownership check is after inspection, before
                // opening the writer. Neither change alters the file length.
                if checks.get() == 2 {
                    if replace {
                        let old = path.with_file_name("old.db");
                        fs::rename(&path, &old)?;
                        fs::copy(old, &path)?;
                    } else {
                        Connection::open(&path)?.execute_batch("pragma user_version=17")?;
                    }
                    assert_eq!(path.metadata()?.len(), bytes);
                }
                Ok(())
            });
            let err = result.err().context("adopted changed empty ledger")?;
            assert_eq!(
                err.to_string(),
                if replace {
                    "startup ledger replaced"
                } else {
                    "not a pristine SQLite ledger"
                }
            );
            assert!(!path.with_file_name(ROLLOUT_RECEIPT).exists());
            let db = connect(&path, false)?;
            assert!(!db.prepare("select 1 from sqlite_schema")?.exists([])?);
            assert_eq!(
                db.query_row("pragma user_version", [], |r| r.get::<_, i64>(0))?,
                if replace { 0 } else { 17 }
            );
        }
        Ok(())
    }
}
