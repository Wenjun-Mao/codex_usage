//! Read-only, revision-pinned SQLite backups and Python-compatible receipts.
use super::{connect, open_reader, privacy, revision, schema};
use anyhow::{Context, Result, ensure};
use chrono::Utc;
use rusqlite::{
    Connection,
    backup::{Backup, StepResult},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const FORMAT: &str = "codex-usage-private-repair-snapshot-1";

pub(super) fn refuse_recovery_writer(path: &Path) -> Result<()> {
    let parent = path.parent().and_then(Path::file_name).unwrap_or_default();
    ensure!(
        !(path
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("ledger.sqlite3"))
            && parent.to_string_lossy().contains(".schema-")
            && parent.to_string_lossy().contains("-backup-")),
        "refusing to write a sealed pre-upgrade recovery snapshot"
    );
    Ok(())
}

#[derive(Deserialize, Serialize, Debug, PartialEq, Eq)]
pub(crate) struct Facts {
    pub schema_version: i64,
    ledger_revision: i64,
    usage_events: i64,
    sources: i64,
}

impl Facts {
    pub fn read(db: &Connection) -> Result<Self> {
        Ok(Self {
            schema_version: schema::number(db, "schema_version")?,
            ledger_revision: revision(db)?,
            usage_events: db
                .query_row("select count(*) from ledger_usage_events", [], |r| r.get(0))?,
            sources: db.query_row("select count(*) from ledger_sources", [], |r| r.get(0))?,
        })
    }
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
struct Manifest {
    format: String,
    created_at: String,
    source: PathBuf,
    source_open_mode: String,
    snapshot: PathBuf,
    size_bytes: u64,
    sha256: String,
    #[serde(flatten)]
    facts: Facts,
}

// The released Python verifier compares the containing directory and opens
// a file: URI. Its URI builder cannot consume Windows verbatim drive paths.
// Normalize the manifest spelling only; private opens still canonicalize.
fn manifest_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    if let Some(std::path::Component::Prefix(prefix)) = path.components().next()
        && matches!(prefix.kind(), std::path::Prefix::VerbatimDisk(_))
        && let Some(drive) = path.to_str().and_then(|s| s.strip_prefix(r"\\?\"))
    {
        return PathBuf::from(drive);
    }
    path.to_owned()
}

fn digest(path: &Path) -> Result<(u64, String)> {
    let mut hash = Sha256::new();
    let bytes = std::io::copy(&mut File::open(path)?, &mut hash)?;
    Ok((bytes, format!("{:x}", hash.finalize())))
}

fn check(db: &Connection, facts: &Facts) -> Result<()> {
    let mut quick = db.prepare("pragma main.quick_check")?;
    let mut rows = quick.query([])?;
    let ok = rows
        .next()?
        .context("missing SQLite quick_check")?
        .get::<_, String>(0)?
        == "ok";
    ensure!(
        ok && rows.next()?.is_none(),
        "snapshot failed SQLite quick_check"
    );
    ensure!(
        !db.prepare("pragma main.foreign_key_check")?.exists([])?,
        "snapshot contains foreign-key violations"
    );
    ensure!(Facts::read(db)? == *facts, "snapshot facts mismatch");
    Ok(())
}

fn copy(source: &Connection, target: &mut Connection, deadline: Instant) -> Result<()> {
    let backup = Backup::new(source, target)?;
    loop {
        let step = backup.step(256)?;
        ensure!(
            Instant::now() < deadline,
            "ledger backup exceeded execution deadline"
        );
        match step {
            StepResult::Done => break,
            StepResult::More => (),
            StepResult::Busy | StepResult::Locked => std::thread::sleep(Duration::from_millis(10)),
            _ => anyhow::bail!("unexpected SQLite backup state"),
        }
    }
    Ok(())
}

/// Create a self-contained backup; destination.parent() must not already exist.
/// Returns the verified snapshot.json path. An interrupted copy is not a receipt.
pub fn create_snapshot(source: &Path, destination: &Path) -> Result<PathBuf> {
    Ok(create_verified(source, destination)?.0)
}

fn create_verified(source: &Path, destination: &Path) -> Result<(PathBuf, Manifest)> {
    let source = privacy::canonical(source, false)?;
    let db = open_reader(&source)?;
    let tx = db.unchecked_transaction()?;
    let facts = Facts::read(&tx)?;
    let absolute = std::path::absolute(destination)?;
    let parent = absolute
        .parent()
        .context("expected a fresh snapshot directory")?;
    ensure!(
        absolute
            .file_name()
            .is_some_and(|n| n != "snapshot.json" && n != "snapshot.pending"),
        "invalid snapshot name"
    );
    privacy::mkdir(parent, false)?;
    let snapshot = privacy::canonical(&absolute, true)?;
    privacy::create(&snapshot, true)?;
    let mut target = connect(&snapshot, true)?;
    target.execute_batch("pragma synchronous=full")?;
    copy(&tx, &mut target, Instant::now() + Duration::from_secs(300))?;
    tx.rollback()?;
    drop(db);
    // No backup sidecar should be needed to restore or authenticate the file.
    let mode: String = target.query_row("pragma main.journal_mode=delete", [], |r| r.get(0))?;
    ensure!(mode == "delete", "cannot seal snapshot");
    check(&target, &facts)?;
    target.close().map_err(|(_, error)| error)?;
    privacy::check_files(&snapshot, true)?;
    let (size_bytes, sha256) = digest(&snapshot)?;
    let receipt = snapshot.with_file_name("snapshot.json");
    let manifest = Manifest {
        format: FORMAT.to_owned(),
        created_at: Utc::now().to_rfc3339(),
        source: manifest_path(&source),
        source_open_mode: "ro".into(),
        snapshot: manifest_path(&snapshot),
        size_bytes,
        sha256,
        facts,
    };
    let pending = receipt.with_file_name("snapshot.pending");
    let mut file = privacy::create(&pending, true)?;
    serde_json::to_writer_pretty(&mut file, &manifest)?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    drop(file);
    let verified = verify(&pending)?;
    ensure!(verified == manifest, "snapshot receipt changed");
    // Publish without replacing an existing receipt. A failed copy, sync or
    // verification leaves only an unverified working directory.
    privacy::publish_new(&pending, &receipt)?;
    #[cfg(unix)]
    {
        File::open(parent)?.sync_all()?;
        File::open(parent.parent().context("missing snapshot root")?)?.sync_all()?;
    }
    Ok((receipt, verified))
}

fn verify(receipt: &Path) -> Result<Manifest> {
    let receipt = privacy::canonical(receipt, false)?;
    ensure!(
        receipt.metadata()?.len() <= 1024 * 1024,
        "oversized snapshot manifest"
    );
    let mut manifest: Manifest = serde_json::from_reader(File::open(&receipt)?)?;
    ensure!(
        manifest.format == FORMAT && manifest.source_open_mode == "ro",
        "unsupported snapshot format"
    );
    let path = privacy::canonical(&manifest.snapshot, false)?;
    ensure!(
        path != receipt && path.parent() == receipt.parent(),
        "snapshot must remain beside its receipt"
    );
    for suffix in ["-wal", "-journal"] {
        let other = privacy::sidecar(&path, suffix);
        ensure!(
            !other.try_exists()? || other.metadata()?.len() == 0,
            "snapshot has unsealed sidecar data"
        );
    }
    let (size, sha) = digest(&path)?;
    ensure!(
        size == manifest.size_bytes && sha == manifest.sha256,
        "snapshot hash/size mismatch"
    );
    let db = open_reader(&path)?;
    let tx = db.unchecked_transaction()?;
    check(&tx, &manifest.facts)?;
    manifest.snapshot = manifest_path(&path);
    Ok(manifest)
}

/// Independently recheck a private, offline snapshot. Never use a live DB as
/// the snapshot destination: verification hashes the physical file.
pub fn verify_snapshot(receipt: &Path) -> Result<Value> {
    ensure!(
        receipt.file_name().is_some_and(|n| n == "snapshot.json"),
        "expected published snapshot.json"
    );
    Ok(serde_json::to_value(verify(receipt)?)?)
}

pub(crate) struct Verified {
    pub receipt: PathBuf,
    pub facts: Facts,
    pub stamp: Stamp,
}

/// Captured from the verified in-memory manifest, not a later file read.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Stamp {
    suffix: String,
    receipt_sha256: String,
}

impl Stamp {
    /// Recheck only a sealed sibling of this ledger. Never follow arbitrary
    /// paths supplied by a restored database or its snapshot manifest.
    pub fn check(&self, path: &Path, revision: i64, hash_contents: bool) -> Result<()> {
        ensure!(
            self.suffix.starts_with(".schema-")
                && self.suffix.len() < 100
                && self.suffix[1..]
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-'),
            "invalid recovery directory"
        );
        let parent = privacy::sidecar(path, &self.suffix);
        let receipt = privacy::canonical(&parent.join("snapshot.json"), false)?;
        ensure!(
            receipt == parent.join("snapshot.json") && receipt.metadata()?.len() <= 1024 * 1024,
            "invalid recovery receipt"
        );
        let raw = std::fs::read(receipt)?;
        ensure!(
            format!("{:x}", Sha256::digest(&raw)) == self.receipt_sha256,
            "recovery receipt changed"
        );
        let manifest: Manifest = serde_json::from_slice(&raw)?;
        let backup = parent.join("ledger.sqlite3");
        ensure!(
            manifest.format == FORMAT
                && manifest.source_open_mode == "ro"
                && manifest.source == manifest_path(path)
                && manifest.snapshot == manifest_path(&backup)
                && (1..=super::SCHEMA_VERSION).contains(&manifest.facts.schema_version)
                && manifest.facts.ledger_revision <= revision
                && privacy::canonical(&backup, false)? == backup
                && backup.metadata()?.len() == manifest.size_bytes,
            "recovery snapshot does not match this ledger"
        );
        for suffix in ["-wal", "-journal", "-shm"] {
            ensure!(
                privacy::inspect(&privacy::sidecar(&backup, suffix), false)?.is_none(),
                "unexpected recovery snapshot sidecar"
            );
        }
        // At restart the exact bytes already verified with SQLite must still
        // be present. A metadata-only check would accept same-size corruption.
        if hash_contents {
            ensure!(
                digest(&backup)? == (manifest.size_bytes, manifest.sha256),
                "recovery snapshot hash mismatch"
            );
        }
        Ok(())
    }
}

pub(crate) fn backup(path: &Path, version: i64) -> Result<Verified> {
    let suffix = format!(
        ".schema-{version}-backup-{}-{}",
        Utc::now().format("%Y%m%dT%H%M%SZ"),
        uuid::Uuid::new_v4().simple()
    );
    let dest = privacy::sidecar(path, &suffix).join("ledger.sqlite3");
    let (receipt, manifest) = create_verified(path, &dest)?;
    ensure!(
        manifest.facts.schema_version == version && manifest.source == manifest_path(path),
        "backup source changed"
    );
    let mut raw = serde_json::to_vec_pretty(&manifest)?;
    raw.push(b'\n');
    Ok(Verified {
        receipt,
        facts: manifest.facts,
        stamp: Stamp {
            suffix,
            receipt_sha256: format!("{:x}", Sha256::digest(raw)),
        },
    })
}
