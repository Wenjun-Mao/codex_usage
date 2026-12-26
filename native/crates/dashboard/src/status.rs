use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension};
use serde_json::{Value, json};
use usage_query::{Selection, midnight};

/// Recovery can finish a source or change a coverage warning without
/// advancing the usage revision. Exclude clock-dependent allowance fields.
pub fn coverage_stamp(db: &Connection) -> Result<String> {
    ensure!(!db.is_autocommit(), "coverage requires a pinned snapshot");
    let evidence = json!([
        usage_account::coverage(db)?,
        usage_account::images(db)?,
        usage_metrics::speed_status(db)?,
    ]);
    Ok(format!("coverage-v1:{}", usage_view::digest(&evidence)))
}

/// Read status, all evidence and all timestamps from the caller's transaction.
pub fn status(db: &Connection, now: DateTime<Utc>) -> Result<Value> {
    ensure!(!db.is_autocommit(), "status requires a pinned snapshot");
    let last = db
        .query_row(
            "select coalesce(completed_at,''),outcome,coalesce(error,'')
        from capture_runs where completed_at is not null order by run_id desc limit 1",
            [],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            },
        )
        .optional()?
        .unwrap_or_else(|| (String::new(), "never".into(), String::new()));
    Ok(json!({
        "ledger_revision":usage_ledger::revision(db)?,
        "last_capture_at":last.0,"last_capture_outcome":last.1,"last_capture_error":last.2,
        "coverage":usage_account::coverage(db)?,
        "image_backfill":usage_account::images(db)?,
        "plan_allowance":usage_account::allowance(db,now.timestamp())?,
        "speed":usage_metrics::speed_status(db)?,
    }))
}

pub fn presentation_scope(s: &Selection, dependency: &Value) -> Result<Value> {
    let epoch = dependency[0].as_str().context("missing ledger instance")?;
    let tomorrow = s.today.succ_opt().context("invalid local report day")?;
    Ok(json!({"timezone":s.timezone.name(),
        "day_start":midnight(s.timezone,s.today)?.timestamp(),
        "day_end":midnight(s.timezone,tomorrow)?.timestamp(),
        "auto_transitions":s.transitions,"ledger_instance":epoch}))
}

/// Task inventory is physical. Transitions apply when attributing usage,
/// not when identifying original sources to list or move.
pub fn projects(db: &Connection, _auto_transitions: bool) -> Result<Value> {
    let mut q = db.prepare(
        "select p.project_key,p.label,p.aliases_json,count(distinct t.task_id)
        from ledger_projects p left join ledger_tasks t using(project_id)
        group by p.project_id order by lower(p.label),p.project_key",
    )?;
    let mut rows = q.query([])?;
    let mut results = Vec::new();
    while let Some(r) = rows.next()? {
        let aliases: String = r.get(2)?;
        let names: Vec<String> = if aliases.is_empty() {
            vec![]
        } else {
            serde_json::from_str(&aliases)?
        };
        results.push(
            json!({"project_key":r.get::<_,String>(0)?,"project_label":r.get::<_,String>(1)?,
            "project_aliases":names,"task_count":r.get::<_,i64>(3)?}),
        );
    }
    Ok(Value::Array(results))
}
