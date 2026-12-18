//! Offline maintenance of an admitted usage ledger.
//!
//! With CODEX_USAGE_NATIVE_SANDBOX pointing to a private marked temporary
//! directory, and the collector and parser stopped:
//!
//! ```text
//! db="$CODEX_USAGE_NATIVE_SANDBOX/home/.codex-usage/usage-ledger.sqlite3"
//! codex-usage-maintain integrity-check --ledger "$db"
//! codex-usage-maintain snapshot --ledger "$db" --destination "$CODEX_USAGE_NATIVE_SANDBOX/save/ledger.sqlite3"
//! codex-usage-maintain verify-snapshot --receipt "$CODEX_USAGE_NATIVE_SANDBOX/save/snapshot.json"
//! codex-usage-maintain migrate --ledger "$db"
//! codex-usage-maintain migrate --ledger "$db" --apply
//! codex-usage-maintain checkpoint --ledger "$db"
//! ```
//!
//! Preflight rehearses on a temporary copy (allow space for two ledgers).
//! Apply independently backs up under lock. For rollback, stop writers,
//! verify the returned receipt and copy the sealed file to a fresh profile;
//! never run a writer against the backup. Migration is not historical repair.

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use codex_usage_native::Sandbox;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use usage_ledger as ledger;
#[cfg(windows)]
use usage_profile::windows::single as single_link;

#[derive(Parser)]
#[command(about = "Offline native profile and ledger maintenance (absolute paths only)")]
struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Initialize an empty private profile. Never adopt an existing directory.
    InitProfile {
        #[arg(long)]
        root: PathBuf,
    },
    /// Rehearse on a disposable copy. Stop the collector and parser before applying.
    Migrate {
        #[arg(long)]
        ledger: PathBuf,
        /// Upgrade in place with a new verified backup. Never retries.
        #[arg(long)]
        apply: bool,
    },
    /// Create a sealed SQLite backup and snapshot.json in a new directory.
    Snapshot {
        #[arg(long)]
        ledger: PathBuf,
        /// File path whose immediate parent must not exist.
        #[arg(long)]
        destination: PathBuf,
    },
    /// Recheck the sealed file, hash, SQLite checks and recorded facts.
    VerifySnapshot {
        #[arg(long)]
        receipt: PathBuf,
    },
    /// Full SQLite integrity and foreign-key checks, not writer qualification.
    IntegrityCheck {
        #[arg(long)]
        ledger: PathBuf,
    },
    /// Request best-effort PASSIVE maintenance via normal writer setup.
    Checkpoint {
        #[arg(long)]
        ledger: PathBuf,
    },
}

fn main() -> Result<()> {
    let command = Args::parse().command;
    if let Command::InitProfile { root } = &command {
        let profile = usage_profile::initialize(root)?;
        writeln!(
            io::stdout().lock(),
            "{}",
            json!({"operation":"init-profile","profile":profile.root(),
            "codex_home":profile.root().join(".codex")})
        )?;
        return Ok(());
    }
    let sandbox = Sandbox::load()?;
    let result = match command {
        Command::InitProfile { .. } => unreachable!(),
        Command::Migrate { ledger, apply } => {
            let path = existing(&sandbox, &ledger)?;
            if apply {
                writable(&sandbox, &path)?;
                let change = apply_migration(&sandbox, &path)?;
                json!({"operation":"migrate", "mode":"apply",
                    "status":if change.receipt.is_some() {"migrated"} else {"already-current"},
                    "from_schema":change.from_schema, "ledger":change.ledger,
                    "receipt":change.receipt})
            } else {
                preflight(&sandbox, &path)?
            }
        }
        Command::Snapshot {
            ledger,
            destination,
        } => {
            let path = existing(&sandbox, &ledger)?;
            let destination = admitted(&sandbox, &destination)?;
            let dir = destination
                .parent()
                .context("missing destination directory")?;
            ensure!(!dir.try_exists()?, "snapshot requires a new directory");
            let receipt = ledger::create_snapshot(&path, &destination)?;
            json!({"operation":"snapshot", "receipt":receipt})
        }
        Command::VerifySnapshot { receipt } => verify(&sandbox, &receipt)?,
        Command::IntegrityCheck { ledger } => {
            let path = existing(&sandbox, &ledger)?;
            let facts = checked(&path)?;
            json!({"operation":"integrity-check", "integrity_check":"ok",
                "foreign_key_violations":0, "ledger":facts})
        }
        Command::Checkpoint { ledger } => {
            let path = existing(&sandbox, &ledger)?;
            writable(&sandbox, &path)?;
            checkpoint(&sandbox, &path)?
        }
    };
    let mut out = io::stdout().lock();
    serde_json::to_writer(&mut out, &result)?;
    writeln!(out)?;
    Ok(())
}

// Ledger receipts use std canonical paths, while a short profile drive path
// has no verbatim prefix. Only rebase an exact spelling of this same root.
fn admitted(sandbox: &Sandbox, path: &Path) -> Result<PathBuf> {
    #[cfg(windows)]
    if !path.starts_with(sandbox.root()) {
        use std::path::{Component, Prefix};
        let root = sandbox.root();
        ensure!(
            matches!(root.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_))),
            "not a local drive profile"
        );
        let mut verbatim = std::ffi::OsString::from(r"\\?\");
        verbatim.push(root);
        let prefix = Path::new(&verbatim);
        ensure!(path.starts_with(prefix), "path outside profile");
        let mut child = root.to_owned();
        for part in path.components().skip(prefix.components().count()) {
            let Component::Normal(name) = part else {
                anyhow::bail!("invalid profile component")
            };
            let name = name.to_str().context("expected UTF-8 ledger path")?;
            ensure!(
                !name.contains([':', '/', '\\']) && !name.ends_with(['.', ' ']),
                "ambiguous verbatim path"
            );
            child.push(name);
        }
        sandbox.require(&child)?;
        // The original source of an offline backup need no longer exist.
        if child.try_exists()? {
            ensure!(child.canonicalize()? == path, "profile path changed");
        }
        return Ok(child);
    }
    sandbox.require(path)?;
    Ok(path.to_owned())
}

fn existing(sandbox: &Sandbox, path: &Path) -> Result<PathBuf> {
    let path = admitted(sandbox, path)?.canonicalize()?;
    let path = admitted(sandbox, &path)?;
    let meta = path.symlink_metadata()?;
    ensure!(
        meta.is_file() && meta.len() > 0,
        "expected a nonempty ledger"
    );
    let name = path
        .file_name()
        .unwrap()
        .to_str()
        .context("expected UTF-8 ledger name")?;
    for suffix in ["-wal", "-shm", "-journal"] {
        let sidecar = path.with_file_name(format!("{name}{suffix}"));
        sandbox.require(&sidecar)?;
        // Do not start hot rollback-journal recovery in this offline tool.
        if suffix == "-journal" && sidecar.try_exists()? {
            ensure!(
                sidecar.metadata()?.len() == 0,
                "unexpected rollback journal"
            );
        }
    }
    Ok(path)
}

fn writable(sandbox: &Sandbox, path: &Path) -> Result<()> {
    for receipt in ["snapshot.json", "snapshot.pending"] {
        let sibling = path.with_file_name(receipt);
        sandbox.require(&sibling)?;
        ensure!(
            !sibling.try_exists()?,
            "refusing mutation in a snapshot directory"
        );
    }
    let name = path.file_name().unwrap().to_string_lossy();
    for role in ["refresh", "maintenance"] {
        sandbox.require(&path.with_file_name(format!(".{name}.{role}.lock")))?;
    }
    sandbox.require(&path.with_file_name("agent.lock"))
}

#[derive(Deserialize)]
struct Paths {
    source: PathBuf,
    snapshot: PathBuf,
}

fn verify(sandbox: &Sandbox, receipt: &Path) -> Result<Value> {
    let receipt = admitted(sandbox, receipt)?;
    ensure!(
        receipt.ends_with("snapshot.json") && receipt.symlink_metadata()?.is_file(),
        "expected published snapshot.json"
    );
    // Check embedded paths *before* the ledger verifier resolves them.
    let file = File::open(&receipt)?;
    #[cfg(windows)]
    single_link(&file)?;
    ensure!(file.metadata()?.len() <= 1_048_576, "oversized receipt");
    let paths: Paths = serde_json::from_reader(file.take(1_048_577))?;
    admitted(sandbox, &paths.source)?;
    let snapshot = admitted(sandbox, &paths.snapshot)?;
    ensure!(
        snapshot.parent() == receipt.parent(),
        "snapshot must be beside receipt"
    );
    existing(sandbox, &snapshot)?;
    Ok(json!({"operation":"verify-snapshot", "receipt":receipt,
        "verified":ledger::verify_snapshot(&receipt)?}))
}

#[derive(Serialize)]
struct Facts {
    schema_version: i64,
    ledger_revision: i64,
    journal_mode: String,
}

fn inspect(db: &rusqlite::Connection) -> Result<Facts> {
    let raw: String = db.query_row(
        "select value from main.ledger_meta where key='schema_version'",
        [],
        |r| r.get(0),
    )?;
    let version: i64 = raw.parse()?;
    ensure!(
        (1..=ledger::SCHEMA_VERSION).contains(&version) && raw == version.to_string(),
        "unsupported ledger schema"
    );
    Ok(Facts {
        schema_version: version,
        ledger_revision: ledger::revision(db)?,
        journal_mode: db.query_row("pragma main.journal_mode", [], |r| r.get(0))?,
    })
}

fn checked(path: &Path) -> Result<Facts> {
    let db = ledger::open_reader(path)?;
    let tx = db.unchecked_transaction()?;
    let facts = inspect(&tx)?;
    let mut stmt = tx.prepare("pragma main.integrity_check")?;
    let mut rows = stmt.query([])?;
    ensure!(
        rows.next()?
            .context("missing integrity result")?
            .get::<_, String>(0)?
            == "ok"
            && rows.next()?.is_none(),
        "SQLite integrity_check failed"
    );
    ensure!(
        !tx.prepare("pragma main.foreign_key_check")?.exists([])?,
        "ledger contains foreign-key violations"
    );
    Ok(facts)
}

fn preflight(sandbox: &Sandbox, path: &Path) -> Result<Value> {
    let scratch = tempfile::Builder::new()
        .prefix(".preflight-")
        .tempdir_in(sandbox.root())?;
    let trial = scratch.path().join("trial/ledger.sqlite3");
    sandbox.require(&trial)?;
    let temporary_receipt = ledger::create_snapshot(path, &trial)?;
    // The trial stops being a sealed backup here; leave no misleading receipt
    // even if the process is interrupted during rehearsal.
    fs::remove_file(temporary_receipt)?;
    let result = apply_migration(sandbox, &trial)?;
    scratch.close()?;
    Ok(json!({"operation":"migrate", "mode":"preflight",
        "would_migrate":result.receipt.is_some(),
        "from_schema":result.from_schema, "target_schema":ledger::SCHEMA_VERSION,
        "backup":"A fresh verified snapshot is required and created on apply for upgrades.",
        "rollback":"Verify the backup receipt and restore into a fresh stopped profile."}))
}

struct Migration {
    from_schema: i64,
    ledger: Facts,
    receipt: Option<PathBuf>,
}

fn apply_migration(sandbox: &Sandbox, path: &Path) -> Result<Migration> {
    let before = checked(path)?;
    let backup = ledger::migrate(path).context(
        "migration failed; inspect schema and adjacent schema backup receipts before retrying",
    )?;
    let after = (|| -> Result<Facts> {
        if let Some(receipt) = &backup {
            admitted(sandbox, receipt)?;
        }
        let facts = checked(path)?;
        ensure!(
            facts.schema_version == ledger::SCHEMA_VERSION,
            "unexpected migrated schema"
        );
        Ok(facts)
    })()
    .with_context(|| format!("post-migration check failed; do not retry; backup: {backup:?}"))?;
    Ok(Migration {
        from_schema: before.schema_version,
        ledger: after,
        receipt: backup,
    })
}

fn checkpoint(sandbox: &Sandbox, path: &Path) -> Result<Value> {
    let owner = path.with_file_name("agent.lock");
    ensure!(owner != path, "invalid ledger path");
    let _owner = lock_owner(sandbox, &owner)?;
    let _parser = ledger::try_lock_refresh(path)?;
    let before = inspect(&ledger::open_reader(path)?)?;
    ensure!(
        before.schema_version == ledger::SCHEMA_VERSION && before.journal_mode == "wal",
        "checkpoint requires a current WAL ledger"
    );
    let db = ledger::open_writer(path)?;
    ledger::checkpoint(&db)?;
    db.close().map_err(|(_, err)| err)?;
    Ok(
        json!({"operation":"checkpoint", "mode":"passive", "status":"best-effort",
        "ledger":before}),
    )
}

// The ledger crate takes the physical maintenance lock during checkpoint,
// but unlike migrate(), expects the caller to hold collector ownership.
fn lock_owner(sandbox: &Sandbox, owner: &Path) -> Result<File> {
    let mut opts = File::options();
    opts.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // OPEN_REPARSE_POINT; allow read/write sharing, not delete.
        opts.custom_flags(0x0020_0000).share_mode(3);
    }
    let file = opts.open(owner)?;
    #[cfg(windows)]
    single_link(&file)?;
    file.try_lock()
        .context("checkpoint requires stopped collector")?;
    sandbox.require(owner)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let held = file.metadata()?;
        let current = owner.symlink_metadata()?;
        ensure!(
            held.dev() == current.dev()
                && held.ino() == current.ino()
                && held.uid() == owner.parent().unwrap().metadata()?.uid(),
            "agent lock changed"
        );
    }
    Ok(file)
}

#[test]
fn profile_paths_round_trip_through_offline_receipts() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let parent = temp.path().canonicalize()?;
    #[cfg(windows)]
    let parent = Path::new(parent.to_str().unwrap().strip_prefix(r"\\?\").unwrap());
    let root = parent.join("trial");
    let sandbox = usage_profile::initialize(&root)?;
    let source = root.join("exports").join("db");
    drop(ledger::open_writer(&source)?);
    let canonical = source.canonicalize()?;
    assert_eq!(existing(&sandbox, &canonical)?, source);
    assert_eq!(existing(&sandbox, &source)?, source);
    assert!(admitted(&sandbox, &parent.join("sibling")).is_err());
    assert!(admitted(&sandbox, &sandbox.marker().canonicalize()?).is_err());
    let dest = root.join("save").join("copy");
    let receipt = ledger::create_snapshot(&source, &dest)?;
    fs::remove_file(source)?;
    verify(&sandbox, &receipt)?;
    verify(&sandbox, &dest.with_file_name("snapshot.json"))?;
    Ok(())
}
