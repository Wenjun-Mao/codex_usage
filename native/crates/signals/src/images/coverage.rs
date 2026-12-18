use crate::{inventory, source::Source};
use anyhow::Result;
use rusqlite::Connection;

fn key(source: &Source) -> String {
    format!("native-images-v1:{}", source.generation)
}

fn guards(source: &Source) -> String {
    format!("{}:{}:{}", source.size, source.head, source.boundary)
}

pub fn installed(db: &Connection, source: &Source) -> Result<bool> {
    Ok(inventory::meta(db, &key(source))?.is_some_and(|v| v == guards(source)))
}

pub fn mark(db: &Connection, source: &Source) -> Result<()> {
    inventory::put(db, &key(source), &guards(source))
}

// Versions without inline capture can still have a previous occurrence's
// workset. Only a complete, checked replay can retire those cache entries.
pub fn finish(db: &Connection, source: &Source) -> Result<bool> {
    let removed = db
        .prepare_cached(
            "DELETE FROM image_operations WHERE file_key=?1 AND NOT EXISTS (
            SELECT 1 FROM ledger_image_events e
            WHERE e.generation_id=?2 AND e.tool_call_id=image_operations.tool_call_id)",
        )?
        .execute((&source.key, source.generation))?;
    mark(db, source)?;
    Ok(removed > 0)
}

// The Python writer captures images inline. Older native writers share
// their image work with timing recovery, even for tasks with no artifacts.
pub fn unresolved(db: &Connection) -> Result<&'static str> {
    let state: i64 = db.prepare_cached(
        "SELECT coalesce(max(CASE
            WHEN s.is_missing OR r.reason IN ('missing_source','unverifiable_or_oversize_source')
            THEN 2 ELSE 1 END),0)
         FROM ledger_generations g JOIN ledger_sources s USING(source_id)
         JOIN schema_meta m ON m.key='native-language-v1:'||s.source_key
         LEFT JOIN speed_recovery r ON r.generation_id=g.generation_id AND r.target_offset=g.captured_size
         LEFT JOIN ledger_meta i ON i.key='native-images-v1:'||g.generation_id
         WHERE g.status='trusted'
           AND i.value IS NOT (g.captured_size||':'||g.head_sha256||':'||g.boundary_sha256)
           AND (r.status IS NULL OR r.status='pending' OR r.reason NOT IN ('','no_usable_timing'))"
    )?.query_row([], |r| r.get(0))?;
    Ok(match state {
        0 => "complete",
        1 => "pending",
        _ => "partial",
    })
}
