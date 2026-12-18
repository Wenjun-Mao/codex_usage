//! Disposable, private storage cache. The diagnostic columns match the
//! Python storage DB. Native metadata has its own versioned identity proof;
//! it never requires opening or migrating a usage ledger.
use crate::{
    content::Metrics,
    inventory::{Entry, Source, Stamp},
    metadata::{self, Metadata},
    scan::{Diagnostic, Outcome, Scanned},
};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use std::{fs, io, path::Path, sync::atomic::AtomicBool, time::Duration};

fn open(home: &Path) -> Result<Connection> {
    let dir = home.join(".codex-usage");
    let builder = fs::DirBuilder::new();
    #[cfg(unix)]
    let builder = {
        use std::os::unix::fs::DirBuilderExt;
        let mut private = builder;
        private.mode(0o700);
        private
    };
    if let Err(e) = builder.create(&dir)
        && e.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(e.into());
    }
    let meta = fs::symlink_metadata(&dir)?;
    ensure!(
        meta.is_dir() && !crate::inventory::alias(&meta),
        "Unsafe storage directory"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
        let handle = fs::File::options()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(&dir)?;
        let meta = handle.metadata()?;
        // SAFETY: geteuid has no preconditions.
        ensure!(
            meta.uid() == unsafe { libc::geteuid() },
            "Foreign storage directory"
        );
        if meta.permissions().mode() & 0o077 != 0 {
            handle.set_permissions(fs::Permissions::from_mode(0o700))?;
        }
    }
    let path = dir.join("storage-diagnostics.sqlite3");
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    if let Err(e) = options.open(&path)
        && e.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(e.into());
    }
    for suffix in ["", "-journal", "-wal", "-shm"] {
        let file = dir.join(format!("storage-diagnostics.sqlite3{suffix}"));
        let m = match fs::symlink_metadata(&file) {
            Ok(meta) => meta,
            Err(e) if !suffix.is_empty() && e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
        };
        ensure!(
            m.is_file() && !crate::inventory::alias(&m),
            "Unsafe storage cache file"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::{MetadataExt, PermissionsExt};
            // SAFETY: geteuid has no preconditions.
            ensure!(
                m.nlink() == 1 && m.uid() == unsafe { libc::geteuid() },
                "Linked or foreign storage cache file"
            );
            if m.mode() & 0o077 != 0 {
                fs::set_permissions(file, fs::Permissions::from_mode(0o600))?;
            }
        }
    }
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.busy_timeout(Duration::from_millis(1500))?;
    db.execute_batch("
        PRAGMA trusted_schema=OFF;
        PRAGMA temp_store=MEMORY;
        CREATE TABLE IF NOT EXISTS native_storage_v1 (
            path TEXT PRIMARY KEY, stamp TEXT NOT NULL, metadata TEXT NOT NULL,
            analyzed_stamp TEXT
        );
        CREATE TABLE IF NOT EXISTS storage_content_diagnostics (
            path TEXT PRIMARY KEY, task_id TEXT NOT NULL, analyzed_offset INTEGER NOT NULL,
            source_device TEXT NOT NULL, source_inode TEXT NOT NULL, source_mtime_ns INTEGER NOT NULL,
            head_sha256 TEXT NOT NULL, boundary_sha256 TEXT NOT NULL,
            compacted_record_count INTEGER NOT NULL, compacted_bytes INTEGER NOT NULL,
            largest_compacted_record_bytes INTEGER NOT NULL, media_compacted_record_count INTEGER NOT NULL,
            embedded_media_occurrence_count INTEGER NOT NULL, unclassified_record_count INTEGER NOT NULL,
            last_analyzed_at TEXT NOT NULL, error TEXT NOT NULL
        );")?;
    Ok(db)
}

fn diagnostic(
    row: &rusqlite::Row<'_>,
    source: &Source,
    meta: &Metadata,
) -> rusqlite::Result<Option<Diagnostic>> {
    let stamp = &source.stamp;
    let count = |key: &str| -> rusqlite::Result<u64> {
        let n = row.get::<_, i64>(key)?;
        u64::try_from(n).map_err(|_| {
            rusqlite::Error::IntegralValueOutOfRange(
                row.as_ref().column_index(key).unwrap_or_default(),
                n,
            )
        })
    };
    let offset = count("analyzed_offset")?;
    if row.get::<_, String>("task_id")? != meta.id
        || row.get::<_, String>("source_device")? != stamp.device.to_string()
        || row.get::<_, String>("source_inode")? != stamp.inode.to_string()
        || !row.get::<_, String>("error")?.is_empty()
        || offset > stamp.size
    {
        return Ok(None);
    }
    let metrics = Metrics {
        records: count("compacted_record_count")?,
        bytes: count("compacted_bytes")?,
        largest: count("largest_compacted_record_bytes")?,
        media_records: count("media_compacted_record_count")?,
        occurrences: count("embedded_media_occurrence_count")?,
        unknown: count("unclassified_record_count")?,
    };
    let head: String = row.get("head_sha256")?;
    let boundary: String = row.get("boundary_sha256")?;
    if [&head, &boundary]
        .iter()
        .any(|s| s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()))
        || metrics.bytes > offset
        || metrics.records > metrics.bytes
        || metrics.largest > metrics.bytes
        || metrics.unknown > offset - metrics.bytes
        || metrics.occurrences > metrics.bytes
        || metrics.media_records > metrics.records
        || metrics.media_records > metrics.occurrences
        || (metrics.records == 0) != (metrics.bytes == 0)
        || (metrics.bytes == 0) != (metrics.largest == 0)
    {
        return Ok(None);
    }
    let proof: Option<String> = row.get("analyzed_stamp")?;
    let current = offset == stamp.size
        && row.get::<_, i64>("source_mtime_ns")? == stamp.mtime
        && proof.is_none_or(|s| serde_json::from_str::<Stamp>(&s).ok().as_ref() == Some(stamp));
    Ok(Some(Diagnostic {
        offset,
        head,
        boundary,
        metrics,
        current,
    }))
}

pub(crate) fn refresh(
    home: &Path,
    sources: &[Source],
    cancel: &AtomicBool,
) -> Result<Vec<(Metadata, Option<Diagnostic>)>> {
    let mut db = open(home)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch("CREATE TEMP TABLE present(path TEXT PRIMARY KEY) WITHOUT ROWID;")?;
    let mut records = Vec::with_capacity(sources.len());
    {
        let mut seen = tx.prepare("INSERT INTO present VALUES (?)")?;
        let mut load =
            tx.prepare("SELECT metadata FROM native_storage_v1 WHERE path=? AND stamp=?")?;
        let mut save = tx.prepare(
            "INSERT INTO native_storage_v1(path,stamp,metadata) VALUES (?,?,?)
            ON CONFLICT(path) DO UPDATE SET stamp=excluded.stamp, metadata=excluded.metadata",
        )?;
        let mut find = tx.prepare(
            "SELECT d.*, n.analyzed_stamp FROM storage_content_diagnostics d
                LEFT JOIN native_storage_v1 n ON d.path=n.path WHERE d.path=?",
        )?;
        for source in sources {
            crate::check(cancel)?;
            let path = source.path.to_str().unwrap();
            let stamp = serde_json::to_string(&source.stamp)?;
            seen.execute([path])?;
            let cached = load
                .query_row(params![path, stamp], |r| r.get::<_, String>(0))
                .optional()?
                .and_then(|s| serde_json::from_str::<Metadata>(&s).ok())
                .filter(|m| m.diagnostic != "session_meta_unreadable" && source.stamp.identified());
            let meta = if let Some(meta) = cached {
                meta
            } else {
                let meta = metadata::inspect(source);
                save.execute(params![path, stamp, serde_json::to_string(&meta)?])?;
                meta
            };
            let diagnostic = find
                .query_row([path], |r| diagnostic(r, source, &meta))
                .optional()?
                .flatten();
            records.push((meta, diagnostic));
        }
    }
    tx.execute_batch(
        "
        DELETE FROM storage_content_diagnostics WHERE path NOT IN (SELECT path FROM present);
        DELETE FROM native_storage_v1 WHERE path NOT IN (SELECT path FROM present);",
    )?;
    crate::check(cancel)?;
    tx.commit()?;
    Ok(records)
}

// Only the coordinator writes, after all read-only workers succeeded. The
// publication gate orders cancellation against the one irreversible commit.
pub(crate) fn publish(
    home: &Path,
    entries: &[(&Entry, Scanned)],
    cancel: &AtomicBool,
    gate: &std::sync::Mutex<bool>,
) -> Result<()> {
    let mut db = open(home)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let now = crate::now();
    {
        let mut save = tx.prepare(
            "INSERT OR REPLACE INTO storage_content_diagnostics (
            path,task_id,analyzed_offset,source_device,source_inode,source_mtime_ns,head_sha256,
            boundary_sha256,compacted_record_count,compacted_bytes,largest_compacted_record_bytes,
            media_compacted_record_count,embedded_media_occurrence_count,unclassified_record_count,
            last_analyzed_at,error) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,'')",
        )?;
        let mut proof = tx.prepare(
            "UPDATE native_storage_v1 SET analyzed_stamp=stamp WHERE path=? AND stamp=?",
        )?;
        for (entry, scan) in entries {
            crate::check(cancel)?;
            entry.source.verify()?;
            if scan.outcome == Outcome::Unchanged {
                continue;
            }
            let path = entry.source.path.to_str().unwrap();
            let stamp = &entry.source.stamp;
            ensure!(
                proof.execute(params![path, serde_json::to_string(stamp)?])? == 1,
                "Storage inventory changed"
            );
            let d = &scan.diagnostic;
            let m = &d.metrics;
            save.execute(params![
                path,
                entry.meta.id,
                i64::try_from(d.offset)?,
                stamp.device.to_string(),
                stamp.inode.to_string(),
                stamp.mtime,
                d.head,
                d.boundary,
                i64::try_from(m.records)?,
                i64::try_from(m.bytes)?,
                i64::try_from(m.largest)?,
                i64::try_from(m.media_records)?,
                i64::try_from(m.occurrences)?,
                i64::try_from(m.unknown)?,
                now
            ])?;
        }
    }
    let mut committed = gate.lock().unwrap();
    crate::check(cancel)?;
    tx.commit()?;
    *committed = true;
    Ok(())
}
