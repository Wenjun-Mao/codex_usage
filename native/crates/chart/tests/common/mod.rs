use anyhow::Result;
use chrono::DateTime;
use rusqlite::Connection;
use serde_json::{Value, json};
use usage_account::{Engine, Snapshot};
use usage_query::{Selection, summarize};

pub fn ledger(test: impl FnOnce(&Connection) -> Result<()>) -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut db = usage_ledger::open_writer(&root.path().join("synthetic.db"))?;
    let tx = db.transaction()?;
    tx.execute_batch(r#"
    insert into ledger_sources(source_id,source_key,path,session_dir,storage_state,source_device,source_inode,
        size_bytes,mtime_ns,last_seen_at,is_missing,is_stale,stale_reason,error)
    values(1,'synthetic','/synthetic','/','active','dev','ino',0,0,'',0,0,'','');
    insert into ledger_generations(generation_id,source_id,generation_key,generation_number,status,
        captured_size,captured_mtime_ns,head_sha256,boundary_sha256,record_count,captured_at)
    values(1,1,'new',2,'trusted',0,0,'','',0,''),(2,1,'old',1,'superseded',0,0,'','',0,'');
    insert into ledger_models values(1,'gpt-6.1-sol'),(2,'unknown<model>'),(3,'codex-auto-review');
    "#)?;
    test(&tx)
}

pub fn event(db: &Connection, id: i64, stamp: &str, model: i64, tokens: i64) -> Result<()> {
    let us = DateTime::parse_from_rfc3339(stamp)?.timestamp_micros();
    let name = format!("p{id:02}");
    db.execute(
        "insert or ignore into ledger_projects values(?,?,?,'[]','git')",
        (id, &name, format!("Project <{id}>")),
    )?;
    db.execute(
        "insert or ignore into ledger_contexts values(?,?,?,'','git','','','','[]')",
        (id, &name, id),
    )?;
    db.execute(
        "insert or ignore into ledger_tasks values(?,'','root','',?,'','','')",
        (&name, id),
    )?;
    db.execute("insert into ledger_usage_events(generation_id,source_record_index,timestamp,timestamp_us,
        task_id,turn_id,model_id,context_id,parent_task_id,usage_role,
        input_tokens,cached_input_tokens,cache_write_input_tokens,output_tokens,reasoning_output_tokens,total_tokens)
        values(1,(select count(*) from ledger_usage_events),?,?,?,'turn',?,?,'','root',?,0,0,0,0,?)",
        (stamp,us,&name,model,id,tokens,tokens))?;
    Ok(())
}

pub fn select(query: Value) -> Result<Selection> {
    Selection::parse(
        &serde_json::from_value(query)?,
        &json!({"timezone":"America/Toronto"}),
        "2026-11-01T14:00:00Z".parse()?,
    )
}

pub fn show(db: &Connection, s: &Selection, state: Option<&Value>) -> Result<(String, Value)> {
    let snapshot = Snapshot {
        connection: db,
        file_id: "fixture",
        revision: 1,
        complete: true,
        now: s.now.timestamp(),
    };
    Engine::default().visit(snapshot, |account| {
        let data = summarize(db, s, account.prices())?;
        usage_chart::render(
            db,
            s,
            &data,
            account,
            usage_chart::Presentation {
                complete: true,
                compact: false,
            },
            "fixture",
            state,
        )
    })
}

pub fn action(nav: &Value, changes: Value) -> Value {
    let mut state = nav["state"].clone();
    for (k, v) in changes.as_object().unwrap() {
        state[k] = v.clone();
    }
    nav["actions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["state"] == state)
        .unwrap_or_else(|| panic!("command not issued: {state}"))["state"]
        .clone()
}
