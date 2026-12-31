//! Recreate the standalone v8 cache layout without depending on an installed CLI.
mod common;
use anyhow::Result;
use common::Fixture;
use serde_json::{Value, json};
use std::{fs, io::Write};

const STAMP: &str = "2026-09-02T10:03:00Z";
fn token(count: i64) -> Value {
    json!({"type":"event_msg","timestamp":STAMP,"payload":{"type":"token_count",
        "info":{"total_token_usage":{"input_tokens":count,"total_tokens":count}}}})
}

fn seed(f: &Fixture) -> Result<fs::File> {
    let sessions = f.home.join("sessions");
    fs::create_dir_all(&sessions)?;
    let mut raw = fs::File::create(sessions.join("rollout-task-1.jsonl"))?;
    for row in [
        json!({"timestamp":STAMP,"type":"session_meta","payload":{"id":"task-1","cwd":"/repo/demo"}}),
        json!({"timestamp":STAMP,"type":"turn_context","payload":{"turn_id":"turn-1","model":"gpt-5.5"}}),
        token(100),
        token(175),
        json!({"timestamp":STAMP,"type":"response_item","payload":{
            "type":"function_call","name":"image_gen","call_id":"call-1",
            "arguments":json!({"prompt":"DO_NOT_RETAIN","model":"gpt-image-2"}).to_string()}}),
        json!({"timestamp":STAMP,"type":"response_item","payload":{
            "type":"function_call_output","call_id":"call-1",
            "output":json!({"data":[{},{}]}).to_string()}}),
    ] {
        writeln!(raw, "{row}")?;
    }
    // Take only parser rows, never the normalized events, revisions or receipts.
    let mut db = usage_ledger::open_writer(&f.root.join("seed/source.db"))?;
    let result = usage_ingest::capture(&mut db, &f.home, false)?;
    assert_eq!(result["file_errors"], 0);
    fs::create_dir_all(f.cache.parent().unwrap())?;
    drop(db);
    let db = rusqlite::Connection::open(&f.cache)?;
    db.execute(
        "attach database ? as source",
        [f.root.join("seed/source.db").to_str().unwrap()],
    )?;
    for table in [
        "files",
        "usage_records",
        "session_metadata",
        "parser_checkpoints",
        "transition_candidates",
        "project_transitions",
        "image_operations",
        "storage_files",
        "storage_content_diagnostics",
    ] {
        db.execute_batch(&format!(
            "create table main.{table} as select * from source.{table}"
        ))?;
    }
    db.execute_batch("create table main.schema_meta(key text primary key,value text);
        insert into main.schema_meta values ('schema_version','8'),('parser_version','6'),('project_transition_version','2');
        update main.parser_checkpoints set state_json=json_remove(state_json,
            '$.history_dependencies','$.history_boundary_digest','$.root_metadata.history_mode');
        detach database source")?;
    Ok(raw)
}

fn check_image(f: &Fixture) -> Result<()> {
    assert_eq!(f.scalar::<i64>("select count(*) from ledger_image_events join ledger_generations using(generation_id) where status='trusted'")?,1);
    assert_eq!(f.scalar::<i64>("select output_count from ledger_image_events join ledger_generations using(generation_id) where status='trusted'")?,2);
    assert_eq!(
        f.scalar::<i64>(
            "select count(*) from image_operations where evidence_json like '%DO_NOT_RETAIN%'"
        )?,
        0
    );
    Ok(())
}

#[test]
fn historical_images_survive_checkpoint_repair_and_incremental_append() -> Result<()> {
    let f = Fixture::new()?;
    let mut raw = seed(&f)?;
    let bytes = fs::read(&f.cache)?;
    assert_eq!(f.plan()?["importable_generations"], 1);
    assert_eq!(f.run(json!({}))?["imported_caches"], 1);
    assert_eq!(f.visible()?, 175);
    check_image(&f)?;
    assert_eq!(f.run(json!({}))?["ledger_changed"], false);
    writeln!(raw, "{}", token(200))?;
    drop(raw);
    for _ in 0..4 {
        let report = usage_ingest::capture(&mut f.db()?, &f.home, false)?;
        if report["baseline_pending"] == false {
            break;
        }
    }
    assert_eq!(f.visible()?, 200);
    check_image(&f)?;
    let idle = usage_ingest::capture(&mut f.db()?, &f.home, false)?;
    assert_eq!(idle["source_bytes_read"], 0);
    assert_eq!(idle["file_errors"], 0);
    assert_eq!(fs::read(&f.cache)?, bytes);
    Ok(())
}
