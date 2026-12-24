//! Schema 7 readers reject unknown persistent triggers. The protected metadata
//! is authoritative on managed profiles; the typed table is its projection.
//! Local triggers maintain the binding, but readers never rely on their presence.
use crate::{
    rollout,
    schema::{Catalog, SCHEMA},
};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension};

const TABLE: &str = include_str!("audio.sql");
const CONTRACT: &str = "native_audio_contract_v1";
const PREFIX: &str = "native_audio_event_v1:";

fn table(db: &Connection) -> Result<bool> {
    ensure!(
        !db.prepare("SELECT 1 FROM temp.sqlite_schema WHERE name COLLATE NOCASE IN ('ledger_meta','ledger_audio_events')")?.exists([])?,
        "shadowed audio accounting table"
    );
    let sql: Option<(String, String)> = db
        .query_row(
            "SELECT type,sql FROM main.sqlite_schema WHERE name='ledger_audio_events' COLLATE NOCASE",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((kind, sql)) = sql else {
        return Ok(false);
    };
    ensure!(
        kind == "table" && sql == TABLE.trim().trim_end_matches(';'),
        "incompatible audio accounting table"
    );
    Ok(true)
}

fn key(row: &str) -> String {
    format!("'{PREFIX}' || {row}.generation_id || ':' || {row}.call_hash")
}

fn value(row: &str) -> String {
    format!(
        "json_array({row}.owner_hash,{row}.receipt_hash,{row}.timestamp_us,{row}.project_id,
         {row}.kind,{row}.outcome,{row}.requested_ms,{row}.elapsed_ms,{row}.wav_bytes,{row}.allow_estimate)"
    )
}

pub(crate) fn validate(db: &Connection, managed: bool) -> Result<bool> {
    let present = table(db)?;
    let marker = db
        .query_row(
            "SELECT value FROM main.ledger_meta WHERE key=?",
            [CONTRACT],
            |r| r.get::<_, String>(0),
        )
        .optional()?;
    if !managed || !present {
        ensure!(
            marker.is_none()
                && !db
                    .prepare("SELECT 1 FROM main.ledger_meta WHERE key GLOB ?")?
                    .exists([format!("{PREFIX}*")])?,
            "orphaned audio binding"
        );
        return Ok(present);
    }
    ensure!(
        marker.as_deref() == Some("1"),
        "missing managed audio binding"
    );
    // The primary key is injective in the metadata key. Comparing both the
    // cardinality and every tuple detects deletions and equal-size rewrites.
    let sql = format!(
        "SELECT (SELECT count(*) FROM main.ledger_meta WHERE key GLOB ?1)
                 = (SELECT count(*) FROM main.ledger_audio_events)
         AND NOT EXISTS (
             SELECT 1 FROM main.ledger_audio_events a
             LEFT JOIN main.ledger_meta m ON m.key={}
             WHERE m.value IS NOT {})",
        key("a"),
        value("a")
    );
    ensure!(
        db.query_row(&sql, [format!("{PREFIX}*")], |r| r.get::<_, bool>(0))?,
        "managed audio evidence changed"
    );
    Ok(true)
}

fn managed(db: &Connection) -> Result<bool> {
    let catalog = Catalog::read(db)?;
    if !rollout::active(db, &catalog)? {
        return Ok(false);
    }
    ensure!(
        catalog.complete(&SCHEMA.guards, &["codex_writer_"]),
        "ledger writer guards are missing or changed"
    );
    catalog.validate_triggers()?;
    Ok(true)
}

pub fn available(db: &Connection) -> Result<bool> {
    // Some read-only report fixtures predate even the optional metadata.
    if !db.table_exists(Some("main"), "ledger_meta")? {
        return table(db);
    }
    validate(db, managed(db)?)
}

fn mark(db: &Connection) -> Result<()> {
    db.execute("INSERT INTO main.ledger_meta VALUES (?1,'1')", [CONTRACT])?;
    Ok(())
}

/// Only initial adoption may bind existing rows, after taking the verified
/// pre-adoption snapshot. A restart never re-signs a missing or damaged proof.
pub(crate) fn adopt(db: &Connection) -> Result<()> {
    if table(db)? {
        mark(db)?;
        db.execute(
            &format!(
                "INSERT INTO main.ledger_meta SELECT {},{} FROM main.ledger_audio_events a",
                key("a"),
                value("a")
            ),
            [],
        )?;
    }
    Ok(())
}

/// Attach only to a managed connection. On a detached report writer the
/// missing capability refuses DML, while report-cache writes remain usable.
pub(crate) fn attach(db: &Connection) -> Result<()> {
    if !table(db)? {
        return Ok(());
    }
    let remove = format!(
        "DELETE FROM ledger_meta WHERE key={} AND value={};
         SELECT CASE WHEN changes()!=1 THEN RAISE(ABORT,'audio proof mismatch') END;",
        key("OLD"),
        value("OLD")
    );
    let add = format!(
        "INSERT INTO ledger_meta VALUES ({},{});",
        key("NEW"),
        value("NEW")
    );
    for (op, body) in [
        ("insert", add.as_str()),
        ("update", &format!("{remove} {add}")),
        ("delete", remove.as_str()),
    ] {
        db.execute_batch(&format!(
            "CREATE TEMP TRIGGER IF NOT EXISTS native_audio_v1_{op}
             AFTER {op} ON main.ledger_audio_events BEGIN
                 SELECT CASE WHEN codex_usage_native_v3() IS NOT 1
                     THEN RAISE(ABORT,'native Codex Usage collector required') END;
                 {body}
             END;"
        ))?;
    }
    Ok(())
}

pub fn install(db: &Connection) -> Result<()> {
    ensure!(
        !db.is_autocommit(),
        "audio installation requires a transaction"
    );
    let managed = managed(db)?;
    let present = validate(db, managed)?;
    if managed {
        ensure!(
            db.query_row("SELECT codex_usage_native_v3() IS 1", [], |r| r
                .get::<_, bool>(0))?,
            "native Codex Usage collector required"
        );
    }
    if !present {
        db.execute(TABLE, [])?;
        if managed {
            mark(db)?;
        }
    }
    if managed {
        attach(db)?;
    }
    Ok(())
}
