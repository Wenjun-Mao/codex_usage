use super::{coverage, handoff::ImageBatch, store};
use crate::{inventory, source::Source};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, params};
use serde_json::Value;

const INVALID: &str = "stale append checkpoint: inconsistent image generation";

/// An append receipt captured *before* the ingest transaction changes the
/// checkpoint. Never construct this for a semantic replay or a stale source.
pub struct VerifiedPrefix {
    source: Source,
    complete: bool,
}

fn checked(db: &Connection, key: &str, generation: i64) -> Result<Source> {
    ensure!(
        !db.is_autocommit(),
        "image publication requires the ingest transaction"
    );
    let source = inventory::source(db, generation)?.context(INVALID)?;
    ensure!(
        source.key == key
            && db
                .prepare_cached(
                    "SELECT 1 FROM ledger_generations g JOIN ledger_sources s USING(source_id)
         JOIN parser_checkpoints p ON p.file_key=s.source_key
         WHERE g.generation_id=? AND g.status='trusted' AND g.captured_size=p.byte_offset
           AND g.record_count=p.next_record_index AND g.head_sha256=p.head_sha256
           AND g.boundary_sha256=p.boundary_sha256 AND s.source_device=p.source_device
           AND s.source_inode=p.source_inode"
                )?
                .exists([generation])?,
        INVALID
    );
    Ok(source)
}

/// Call only after ingest's prior head/boundary checks, while the generation
/// and parser checkpoint still refer to the old prefix. The database checks
/// below complement, but cannot substitute for, those file guard checks.
pub fn verified_prefix(
    db: &Connection,
    key: &str,
    generation: i64,
    offset: u64,
) -> Result<VerifiedPrefix> {
    let source = checked(db, key, generation)?;
    ensure!(source.size == offset, INVALID);
    let pending: Value = db
        .prepare_cached(
            "SELECT coalesce(json_extract(state_json,'$.image_capture'),'[]')
         FROM parser_checkpoints WHERE file_key=?",
        )?
        .query_row([key], |r| r.get(0))?;
    let pending = ImageBatch::new(pending.as_array().context(INVALID)?)?;
    for op in &pending.pending {
        ensure!(
            db.prepare_cached(
                "SELECT 1 FROM ledger_image_events WHERE generation_id=?1 AND tool_call_id=?2
             AND task_id=?3 AND root_task_id=?4 AND timestamp=?5 AND turn_id=?6
             AND usage_role=?7 AND kind=?8 AND outcome='attempted'"
            )?
            .exists(params![
                generation,
                op.tool_call_id,
                op.task_id,
                op.root_task_id,
                op.timestamp,
                op.turn_id,
                op.usage_role,
                op.kind
            ])?,
            INVALID
        );
    }
    let complete = coverage::installed(db, &source)?
        || db
            .prepare_cached(
                "SELECT 1 WHERE NOT EXISTS (
            SELECT 1 FROM schema_meta WHERE key='native-language-v1:'||?1
            AND json_extract(value,'$.offset')=?2)
         OR EXISTS (SELECT 1 FROM speed_recovery WHERE generation_id=?3
            AND target_offset=?2 AND status!='pending' AND reason IN ('','no_usable_timing'))",
            )?
            .exists(params![key, i64::try_from(offset)?, generation])?;
    Ok(VerifiedPrefix { source, complete })
}

impl ImageBatch {
    /// Publish into ingest's transaction after generation and checkpoint
    /// installation. Ingest owns the single revision advance and commit.
    pub fn publish(
        self,
        db: &Connection,
        key: &str,
        generation: i64,
        prefix: Option<VerifiedPrefix>,
    ) -> Result<()> {
        let target = checked(db, key, generation)?;
        let complete = if let Some(prefix) = prefix {
            let old = &prefix.source;
            ensure!(
                old.key == key && target.size >= old.size && target.records >= old.records,
                INVALID
            );
            if target.generation != old.generation {
                transfer(db, old, &target)?;
            }
            prefix.complete
        } else {
            // A full replay is authoritative only in a fresh occurrence.
            ensure!(
                !db.prepare_cached(
                    "SELECT 1 FROM ledger_image_events WHERE generation_id=? LIMIT 1"
                )?
                .exists([generation])?,
                INVALID
            );
            db.prepare_cached("DELETE FROM image_operations WHERE file_key=?")?
                .execute([key])?;
            true
        };
        store::publish(db, key, generation, &self.changes)?;
        if complete {
            coverage::mark(db, &target)?;
        }
        Ok(())
    }
}

fn transfer(db: &Connection, old: &Source, target: &Source) -> Result<()> {
    ensure!(db.prepare_cached(
        "SELECT 1 FROM ledger_generations prior JOIN ledger_generations current USING(source_id)
         WHERE prior.generation_id=?1 AND current.generation_id=?2
           AND prior.status='superseded' AND current.status='trusted'
           AND prior.generation_number<current.generation_number
           AND prior.captured_size=?3 AND prior.head_sha256=?4 AND prior.boundary_sha256=?5
           AND prior.record_count=?6
           AND NOT EXISTS(SELECT 1 FROM ledger_image_events WHERE generation_id=?2)"
    )?.exists(params![old.generation, target.generation, i64::try_from(old.size)?,
        old.head, old.boundary, old.records])?, INVALID);
    // Copy normalized facts verbatim; an obsolete parser cache or a now
    // absent artifact must not alter the previous occurrence's evidence.
    let copied = db.prepare_cached(
        "INSERT INTO ledger_image_events (
            generation_id,tool_call_id,timestamp,timestamp_us,task_id,root_task_id,usage_role,turn_id,
            project_id,kind,outcome,output_count,output_width,output_height,output_format,quality,
            model_family,model_variant,model_raw_identity,evidence_json,usage_json)
         SELECT ?2,tool_call_id,timestamp,timestamp_us,task_id,root_task_id,usage_role,turn_id,
            project_id,kind,outcome,output_count,output_width,output_height,output_format,quality,
            model_family,model_variant,model_raw_identity,evidence_json,usage_json
         FROM ledger_image_events WHERE generation_id=?1 ORDER BY image_event_id"
    )?.execute((old.generation, target.generation))?;
    db.prepare_cached("DELETE FROM image_operations WHERE file_key=?")?
        .execute([&old.key])?;
    let restored = db
        .prepare_cached(
            "INSERT INTO image_operations (
            file_key,tool_call_id,timestamp,timestamp_us,task_id,root_task_id,usage_role,turn_id,
            project_key,project_label,kind,outcome,output_count,output_width,output_height,
            output_format,quality,evidence_json,usage_json)
         SELECT ?1,tool_call_id,timestamp,timestamp_us,task_id,root_task_id,usage_role,turn_id,
            p.project_key,p.label,kind,outcome,output_count,output_width,output_height,
            output_format,quality,evidence_json,usage_json
         FROM ledger_image_events JOIN ledger_projects p USING(project_id) WHERE generation_id=?2",
        )?
        .execute((&old.key, target.generation))?;
    ensure!(restored == copied, INVALID);
    Ok(())
}
