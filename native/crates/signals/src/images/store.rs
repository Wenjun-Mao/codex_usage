use super::{Changes, Operation, artifacts};
use crate::encoding::{dump, time};
use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

pub(super) fn micros(op: &Operation) -> Result<i64> {
    let at = time(&Value::String(op.timestamp.clone())).context("invalid image timestamp")?;
    Ok(((at.timestamp_micros() as f64 / 1e6) * 1e6) as i64)
}

pub(super) fn attribution(db: &Connection, key: &str, op: &Operation) -> Result<(String, String)> {
    Ok(db
        .prepare_cached(
            "SELECT project_key,project_label FROM session_metadata
             WHERE file_key=?1 AND session_id=?2 AND project_key LIKE 'https://%'
             AND (lower(rtrim(replace(cwd,char(92),'/'),'/'))=?3
               OR EXISTS(SELECT 1 FROM json_each(project_aliases_json) WHERE value=?3))",
        )?
        .query_row(params![key, op.task_id, op.project_key], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .optional()?
        .unwrap_or_else(|| (op.project_key.clone(), op.project_label.clone())))
}

pub fn publish(db: &Connection, key: &str, generation: i64, changes: &Changes) -> Result<bool> {
    write(db, key, generation, changes, false)
}

/// Historical slices can end after the invocation but before its result.
/// They may fill missing calls or enrich matching artifact metadata, not
/// revise the language writer's settled outcome, count or usage.
pub fn recover(db: &Connection, key: &str, generation: i64, changes: &Changes) -> Result<bool> {
    write(db, key, generation, changes, true)
}

fn write(
    db: &Connection,
    key: &str,
    generation: i64,
    changes: &Changes,
    recovering: bool,
) -> Result<bool> {
    let mut changed = false;
    for op in changes.values() {
        if op.is_item()
            && db
                .prepare_cached(
                    "SELECT 1 FROM ledger_image_events WHERE generation_id=? AND tool_call_id=?",
                )?
                .exists(params![generation, op.tool_call_id])?
        {
            continue;
        }
        let micros = micros(op)?;
        let evidence = dump(&json!(op.evidence), true);
        let usage = dump(&op.usage, true);
        if recovering {
            let prior = op.prior_extension().map(|old| dump(&old.usage, true));
            if db.prepare_cached(
                "SELECT 1 FROM ledger_image_events WHERE generation_id=? AND tool_call_id=?
                 AND outcome!='attempted' AND (outcome!=? OR
                   ((output_count!=? OR usage_json!=?) AND
                    (output_count!=1 OR usage_json IS NOT ? OR timestamp_us!=? OR task_id!=? OR turn_id!=?)))"
            )?.exists(params![generation,op.tool_call_id,op.outcome,op.output_count,usage,
                prior,micros,op.task_id,op.turn_id])? {
                continue;
            }
        }
        changed = true;
        let (family, variant, raw) = artifacts::model(&op.evidence);
        let (project_key, label) = attribution(db, key, op)?;
        let project = project(db, op, &project_key, &label)?;
        db.prepare_cached("INSERT OR REPLACE INTO image_operations (
            file_key,tool_call_id,timestamp,timestamp_us,task_id,root_task_id,usage_role,turn_id,
            project_key,project_label,kind,outcome,output_count,output_width,output_height,
            output_format,quality,evidence_json,usage_json) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)")?
            .execute(params![key,op.tool_call_id,op.timestamp,micros,op.task_id,op.root_task_id,op.usage_role,
                op.turn_id,project_key,label,op.kind,op.outcome,op.output_count,op.output_width,
                op.output_height,op.output_format,op.quality,evidence,usage])?;
        db.prepare_cached("INSERT INTO ledger_image_events (
            generation_id,tool_call_id,timestamp,timestamp_us,task_id,root_task_id,usage_role,turn_id,
            project_id,kind,outcome,output_count,output_width,output_height,output_format,quality,
            model_family,model_variant,model_raw_identity,evidence_json,usage_json)
            VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)
            ON CONFLICT(generation_id,tool_call_id) DO UPDATE SET
                timestamp=excluded.timestamp, timestamp_us=excluded.timestamp_us,
                task_id=excluded.task_id, root_task_id=excluded.root_task_id,
                usage_role=excluded.usage_role, turn_id=excluded.turn_id, project_id=excluded.project_id,
                kind=excluded.kind,outcome=excluded.outcome, output_count=excluded.output_count,
                output_width=excluded.output_width, output_height=excluded.output_height,
                output_format=excluded.output_format, quality=excluded.quality,
                model_family=excluded.model_family, model_variant=excluded.model_variant,
                model_raw_identity=excluded.model_raw_identity, evidence_json=excluded.evidence_json,
                usage_json=excluded.usage_json")?
            .execute(params![generation,op.tool_call_id,op.timestamp,micros,op.task_id,op.root_task_id,
                op.usage_role,op.turn_id,project,op.kind,op.outcome,op.output_count,op.output_width,
                op.output_height,op.output_format,op.quality,family,variant,raw,evidence,usage])?;
    }
    Ok(changed)
}

fn project(db: &Connection, op: &Operation, key: &str, label: &str) -> Result<i64> {
    let project=db.prepare_cached("INSERT INTO ledger_projects (project_key,label,aliases_json,repository_url)
        VALUES (?,?,'[]','') ON CONFLICT(project_key) DO UPDATE SET label=excluded.label RETURNING project_id")?
        .query_row(params![key,label],|r|r.get::<_,i64>(0))?;
    let parent = if op.root_task_id != op.task_id {
        &op.root_task_id
    } else {
        ""
    };
    db.prepare_cached("INSERT INTO ledger_tasks (task_id,parent_task_id,usage_role,title,project_id,cwd,first_seen_at,last_seen_at)
        VALUES (?1,?2,?3,?1,?4,'',?5,?5) ON CONFLICT(task_id) DO UPDATE SET
            project_id=excluded.project_id,last_seen_at=max(ledger_tasks.last_seen_at,excluded.last_seen_at)")?
        .execute(params![op.task_id,parent,op.usage_role,project,op.timestamp])?;
    Ok(project)
}
