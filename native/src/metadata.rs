use anyhow::Result;
use chrono::{DateTime, Utc};
use rusqlite::Connection;
use serde_json::{Value, json};
use usage_query::{Query, Selection};

/// Capabilities describe this writer, not the transport version.
const CAPABILITIES: [&str; 9] = [
    "physical-lineage-accounting-v2",
    "custom-report-range",
    "agent-activity",
    "image-generation-accounting",
    "observed-output-speed-v1",
    "usage-allowance-breakdown-v1",
    "on-demand-allowance-history-v1",
    "plan-allowance",
    "private-companion-v1",
];

pub fn status(db: &Connection, settings: &Value, now: DateTime<Utc>) -> Result<Value> {
    let mut status = usage_dashboard::status(db, now)?;
    // Discovery and shutdown still need a healthy transport when the user
    // has configured an invalid time zone. Never invent a calendar scope.
    if let Ok(s) = Selection::parse(&Query::new(), settings, now) {
        status["report_scope"] =
            usage_dashboard::presentation_scope(&s, &usage_account::dependency(db)?)?;
    }
    status["capabilities"] = json!(CAPABILITIES);
    Ok(status)
}

pub fn tasks(db: &Connection, project: Option<&str>) -> Result<Value> {
    let mut stmt = db.prepare(
        "select t.task_id,t.parent_task_id,t.usage_role,t.title,t.project_id,
        t.cwd,t.first_seen_at,t.last_seen_at,p.project_key,p.label from ledger_tasks t
        left join ledger_projects p using(project_id) where ?1 is null or p.project_key=?1
        order by t.last_seen_at desc,t.task_id",
    )?;
    let rows=stmt.query_map([project.filter(|p|!p.is_empty())],|r|{
        let text=|i:usize|r.get::<_,Option<String>>(i);
        Ok(json!({"task_id":text(0)?,"parent_task_id":text(1)?,"usage_role":text(2)?,"title":text(3)?,
            "project_id":r.get::<_,Option<i64>>(4)?,"cwd":text(5)?,"first_seen_at":text(6)?,"last_seen_at":text(7)?,
            "project_key":text(8)?,"project_label":text(9)?}))
    })?.collect::<rusqlite::Result<Vec<Value>>>()?;
    Ok(json!({"tasks":rows}))
}

pub fn transitions(db: &Connection) -> Result<Value> {
    let mut stmt=db.prepare("select source_key,source_label,target_key,target_label,effective_from,confidence,evidence_json,task_ids_json
        from ledger_transitions order by effective_from,source_key,target_key")?;
    let mut entries = Vec::new();
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let text = |i: usize| row.get::<_, String>(i);
        let Ok(at) = DateTime::parse_from_rfc3339(&text(4)?) else {
            continue;
        };
        let items = |s: String| -> Result<Vec<String>> {
            Ok(if s.is_empty() {
                vec![]
            } else {
                serde_json::from_str(&s)?
            })
        };
        entries.push(json!({"source_key":text(0)?,"source_label":text(1)?,"target_key":text(2)?,"target_label":text(3)?,
            "effective_from":at.to_rfc3339(),"confidence":row.get::<_,i64>(5)?,"evidence":items(text(6)?)?,"thread_ids":items(text(7)?)?}));
    }
    Ok(json!({"transitions":entries}))
}
