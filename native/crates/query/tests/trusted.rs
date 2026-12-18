use anyhow::Result;
use chrono::DateTime;
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use usage_query::{Selection, export, summarize};

fn setup(db: &Connection) -> Result<()> {
    db.execute_batch(r#"
    insert into ledger_sources(source_id,source_key,path,session_dir,storage_state,source_device,source_inode,
        size_bytes,mtime_ns,last_seen_at,is_missing,is_stale,stale_reason,error)
    values (1,'synthetic','/a','/','active','dev','ino',0,0,'',0,0,'','');
    insert into ledger_generations(generation_id,source_id,generation_key,generation_number,status,
        captured_size,captured_mtime_ns,head_sha256,boundary_sha256,record_count,captured_at)
    values (1,1,'new',2,'trusted',0,0,'','',0,''), (2,1,'old',1,'superseded',0,0,'','',0,'');
    insert into ledger_projects values(1,'core','Core','[]','git'),(2,'scratch','Scratch','[]','');
    insert into ledger_contexts values(1,'first',1,'','git','','','','["legacy"]'),
        (2,'second',2,'','','','','','["fallback"]');
    insert into ledger_models values(1,'gpt-6.3-astra'),(2,'not-priced'),(3,'codex-auto-review');
    insert into ledger_tasks values('top','','root','Parent of parent',1,'','',''),
        ('owner','top','subagent','Quoted, agent',1,'','',''),
        ('child','owner','subagent','',2,'','','');
    insert into ledger_transitions values(1,'child','core','Core','target','Moved',
        '2026-11-01T06:00:00Z',100,'[]','["child"]');
    "#)?;
    // Child sorts before parent. Two different UTC occurrences of local 01:30.
    for (n, (at, task, id, model, turn)) in [
        ("05:30", "child", 1, 1, "a"),
        ("06:30", "child", 1, 1, "a"),
        ("06:32", "child", 1, 2, "a"),
        ("06:33", "child", 1, 3, ""),
        ("06:45", "owner", 1, 1, "a"),
        ("06:46", "owner", 2, 2, "b"),
    ]
    .into_iter()
    .enumerate()
    {
        let stamp = format!("2026-11-01T{at}:00Z");
        let us = DateTime::parse_from_rfc3339(&stamp)?.timestamp_micros();
        let (ctx, parent) = if task == "owner" {
            (1, "top")
        } else {
            (2, "owner")
        };
        db.execute("insert into ledger_usage_events(generation_id,source_record_index,timestamp,timestamp_us,
            task_id,turn_id,model_id,context_id,parent_task_id,usage_role,
            input_tokens,cached_input_tokens,cache_write_input_tokens,output_tokens,reasoning_output_tokens,total_tokens)
            values(?,?,?,?,?,?,?,?,?,'subagent',110,20,5,40,10,150)",
            params![id,n as i64,stamp,us,task,turn,model,ctx,parent])?;
    }
    Ok(())
}

fn select(q: Value) -> Result<Selection> {
    Selection::parse(
        &serde_json::from_value(q)?,
        &json!({"timezone":"America/Toronto"}),
        "2026-11-01T14:00:00Z".parse()?,
    )
}

#[test]
fn lineage_moves_fold_and_csv() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut db = usage_ledger::open_writer(&dir.path().join("test.db"))?;
    let tx = db.transaction()?;
    setup(&tx)?;
    let prices = usage_account::price_book(&tx)?;
    let s = select(json!({"range":["today"]}))?;
    let report = summarize(&tx, &s, &prices)?;
    assert_eq!(report.all.total.total(), 750);
    assert_eq!(report.all.total.responses, 5);
    assert_eq!(report.all.total.excluded, 150);
    assert_eq!(report.projects["core"].total.total(), 300);
    assert_eq!(report.projects["target"].total.total(), 450);
    assert_eq!(report.all.economics.metrics.turn_count, 3);
    assert_eq!(report.all.economics.coverage.measured_responses, 4);
    let day = &report.days[&s.today];
    assert_eq!(day.roots.len(), 1);
    assert!(day.roots.contains("top"));
    assert_eq!(day.subs.len(), 2);
    assert_eq!(day.occurrences.len(), 2);
    assert_eq!(day.hours.len(), 1);
    let csv = export(&tx, &s)?;
    assert_eq!(csv["row_count"], 2);
    assert!(csv["csv"].as_str().unwrap().ends_with(concat!(
        "2026-11-01,child,Subagent child,Subagent,top,core; target,Core; Moved,440,80,160,40,600,4\n",
        "2026-11-01,owner,\"Quoted, agent\",Subagent,top,core,Core,110,20,40,10,150,1\n")));
    let selected = select(json!({"range":["all"],"project_key":["fallback"]}))?;
    assert_eq!(summarize(&tx, &selected, &prices)?.all.total.total(), 600);
    assert_eq!(export(&tx, &selected)?["row_count"], 1);
    Ok(())
}
