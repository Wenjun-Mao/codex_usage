//! Private, schema-7 Codex Usage ledger. Paths name database files, not homes.
mod admission;
pub mod audio;
mod identity;
mod images;
mod maintenance;
mod migration;
mod owner;
mod privacy;
mod reclaim;
mod rollout;
mod schema;
mod snapshot;
mod tracking;

use admission::Lease;
use anyhow::{Context, Result, ensure};
pub use identity::file_identity;
pub use images::TRUSTED_IMAGES;
pub use maintenance::{RefreshLock, checkpoint, try_lock_refresh};
pub use migration::migrate;
pub use owner::CollectorLock;
pub use reclaim::CheckpointResult;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub use rollout::FleetDraft;
pub use rollout::{ROLLOUT_RECEIPT, read_after_capture, verify_managed_reader};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, functions::FunctionFlags};
use schema::Catalog;
use serde_json::{Value, json};
pub use snapshot::{create_snapshot, verify_snapshot};
use std::{path::Path, time::Duration};
pub use tracking::ensure_allowance_tracking;

pub const SCHEMA_VERSION: i64 = 7;
pub const WRITER_EPOCH: i64 = 1;
pub const SQLITE_SOURCE_ID: &str =
    "2026-10-16 14:45:20 555e07ef33f69a0957d24d8e555b702464a131d6f1607f4c3c1e4551e8e6ca76";

/// Diagnostics from the linked engine, never from the system SQLite CLI.
pub fn identity() -> Result<Value> {
    let db = Connection::open_in_memory()?;
    let (version, source): (String, String) =
        db.query_row("select sqlite_version(), sqlite_source_id()", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
    let mut options = db
        .prepare("pragma compile_options")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    options.sort();
    Ok(
        json!({"version": version, "source_id": source, "compile_options": options,
        "binding": "rusqlite (bundled)", "runtime": "rust"}),
    )
}

fn require_engine() -> Result<()> {
    static CHECKED: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    if CHECKED.get().is_none() {
        let info = identity()?;
        ensure!(
            info["version"] == "3.54.1" && info["source_id"] == SQLITE_SOURCE_ID,
            "unsupported SQLite engine; expected official SQLite 3.54.1"
        );
        let options = info["compile_options"]
            .as_array()
            .context("missing SQLite build options")?;
        ensure!(
            options
                .iter()
                .any(|v| v == "THREADSAFE=1" || v == "THREADSAFE=2")
                && options.iter().any(|v| v == "ENABLE_DBSTAT_VTAB"),
            "incompatible SQLite compile options"
        );
        let _ = CHECKED.set(());
    }
    Ok(())
}

fn connect(path: &Path, writer: bool) -> Result<Connection> {
    connect_with_policy(path, writer, false)
}

fn connect_with_policy(path: &Path, writer: bool, maintenance: bool) -> Result<Connection> {
    require_engine()?;
    let access = if writer {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    } else {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    };
    let db = Connection::open_with_flags(
        path,
        access
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW
            | OpenFlags::SQLITE_OPEN_PRIVATE_CACHE,
    )?;
    if maintenance {
        db.set_db_config(
            rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
            true,
        )?;
        db.busy_timeout(Duration::ZERO)?;
    } else {
        db.busy_timeout(Duration::from_secs(5))?;
    }
    db.execute_batch("pragma foreign_keys=on; pragma trusted_schema=off;")?;
    if writer {
        ensure!(!db.is_readonly("main")?, "ledger is read-only");
        db.create_scalar_function(
            "codex_usage_writer_epoch",
            0,
            FunctionFlags::SQLITE_UTF8
                | FunctionFlags::SQLITE_DETERMINISTIC
                | FunctionFlags::SQLITE_INNOCUOUS,
            |_| Ok(WRITER_EPOCH),
        )?;
        db.execute_batch("pragma synchronous=normal")?;
    } else {
        db.execute_batch("pragma query_only=on")?;
    }
    Ok(db)
}

/// Read-only inspection is allowed even when a writer upgrade is needed.
pub fn open_reader(path: &Path) -> Result<Connection> {
    let path = privacy::canonical(path, false)?;
    let lease = Lease::acquire(&path, false);
    let db = connect(&path, false)?;
    lease.attach(&db)?;
    Ok(db)
}

fn enable_wal(db: &Connection) -> Result<()> {
    let mode: String = db.query_row("pragma main.journal_mode=wal", [], |r| r.get(0))?;
    ensure!(mode == "wal", "cannot enable SQLite WAL");
    Ok(())
}

/// Acquire process-local admission before opening SQLite. Nested setup on the
/// same thread is supported, not nested write transactions on distinct handles.
/// Keep writers request-scoped; readers do not wait for this lease.
pub fn open_writer(path: &Path) -> Result<Connection> {
    writer(path, None)
}

fn writer(path: &Path, startup: Option<&dyn Fn() -> Result<()>>) -> Result<Connection> {
    let path = privacy::canonical(path, true)?;
    snapshot::refuse_recovery_writer(&path)?;
    let lease = Lease::acquire(&path, true);
    let existed = privacy::check_files(&path, false)?;
    let fresh = !existed || path.metadata()?.len() == 0;
    let binding = lease.binding();
    if binding.is_some() {
        ensure!(!fresh, "adopted ledger missing or empty");
    } else {
        rollout::check_unmanaged(&path)?;
    }
    // Inspect existing databases read-only before chmod or writable setup.
    // Only the collector holding both locks may run a verified upgrade.
    let inspected = if fresh {
        None
    } else if let Some(verify) = startup {
        Some(migration::prepare_startup(&path, verify)?)
    } else {
        let probe = connect(&path, false)?;
        let tx = probe.unchecked_transaction()?;
        Catalog::read(&tx)?.validate(&tx)?;
        None
    };
    if let Some(verify) = startup {
        verify()?;
    }
    privacy::mkdir(path.parent().unwrap(), true)?;
    if !existed {
        privacy::create(&path, true)?;
    }
    privacy::check_files(&path, true)?;
    let mut db = connect(&path, true)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if let Some(expected) = inspected {
        ensure!(file_identity(&tx)? == expected, "startup ledger replaced");
    }
    let catalog = Catalog::read(&tx)?;
    let catalog = if catalog.version(&tx)? == 0 {
        ensure!(fresh, "existing ledger lost its metadata");
        schema::fresh(&tx)?;
        Catalog::read(&tx)?
    } else {
        catalog
    };
    catalog.validate(&tx)?;
    rollout::admit_writer(&tx, &path, binding.as_ref())?;
    tracking::prepare(&tx, &catalog)?;
    if let Some(verify) = startup {
        verify()?;
    }
    tx.commit()?;
    enable_wal(&db)?;
    privacy::check_files(&path, true)?;
    lease.attach(&db)?;
    Ok(db)
}

pub fn revision(db: &Connection) -> Result<i64> {
    schema::number(db, "ledger_revision")
}

fn require_writer(db: &Connection) -> Result<()> {
    ensure!(
        !db.is_autocommit(),
        "ledger mutation requires a transaction"
    );
    let epoch: i64 = db.query_row("select codex_usage_writer_epoch()", [], |r| r.get(0))?;
    ensure!(
        epoch == WRITER_EPOCH
            && schema::number(db, "schema_version")? == SCHEMA_VERSION
            && schema::number(db, "accounting_writer_epoch")? == WRITER_EPOCH,
        "unsupported ledger writer contract"
    );
    Ok(())
}

/// Advance exactly once as part of the caller's transaction, never commit it.
pub fn advance(db: &Connection) -> Result<i64> {
    require_writer(db)?;
    let current = revision(db)?;
    let next = current.checked_add(1).context("ledger revision overflow")?;
    let changed = db.execute(
        "update main.ledger_meta set value=?1 where key='ledger_revision' and value=?2",
        [next.to_string(), current.to_string()],
    )?;
    ensure!(changed == 1, "ledger revision changed during publication");
    Ok(next)
}
