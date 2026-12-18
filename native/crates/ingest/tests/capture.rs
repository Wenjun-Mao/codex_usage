mod common;
use common::*;
use serde_json::json;
use std::{
    fs::{self, OpenOptions},
    io::Write,
};

#[test]
fn append_consumes_partial_row_once_and_preserves_events() {
    let f = setup();
    let input = f.file("sample.jsonl");
    let large =
        json!({"type":"response_item","payload":{"type":"message","text":"X".repeat(4*1024*1024)}});
    append(
        &input,
        &[
            meta("sample"),
            large,
            turn("one", "gpt-6.2-sol", 1),
            token(100, 2),
        ],
    );
    let line = token(150, 3).to_string();
    let mut out = OpenOptions::new().append(true).open(&input).unwrap();
    write!(out, "{}", &line[..78]).unwrap();
    let first = f.capture();
    assert_eq!(first["files_full_parsed"], 1, "{first}");
    assert_eq!(first["pending_bytes"], 78);
    assert_eq!(f.totals(), [100]);
    let first_id: i64 = f.scalar("select event_id from ledger_usage_events");
    let rev = f.revision();
    assert_eq!(f.capture()["source_bytes_read"], 0);
    assert_eq!(rev, f.revision());
    writeln!(out, "{}", &line[78..]).unwrap();
    let mut quota = token(0, 4);
    quota["payload"]["info"]["total_token_usage"] = json!(null);
    append(&input, &[quota, token(150, 5), token(0, 6), token(27, 7)]);
    let second = f.capture();
    assert_eq!(second["files_appended"], 1, "{second}");
    assert_eq!(second["pending_files"], 0);
    assert!(second["source_bytes_read"].as_u64().unwrap() < 300_000);
    assert_eq!(f.totals(), [100, 50, 27]);
    assert_eq!(
        first_id,
        f.scalar::<i64>("select min(event_id) from ledger_usage_events")
    );
    assert_eq!(rev + 1, f.revision());
    assert_eq!(f.capture()["source_bytes_read"], 0);
}

#[test]
fn publication_failure_rolls_back_both_layers() {
    let f = setup();
    let input = f.file("root.jsonl");
    append(&input, &[meta("root"), token(100, 1)]);
    f.capture();
    let rev = f.revision();
    let extent: i64 = f.scalar("select byte_offset from parser_checkpoints");
    append(&input, &[token(120, 2)]);
    let mut db = f.open();
    db.execute_batch("create temp trigger interrupt before insert on ledger_usage_events begin select raise(abort,'interrupted');end").unwrap();
    let error = usage_ingest::capture(&mut db, &f.home, false).unwrap_err();
    assert!(error.to_string().contains("interrupted"), "{error:?}");
    drop(db);
    assert_eq!(f.totals(), [100]);
    assert_eq!(
        extent,
        f.scalar::<i64>("select byte_offset from parser_checkpoints")
    );
    assert_eq!(rev, f.revision());
    assert_eq!(f.capture()["files_appended"], 1);
    assert_eq!(f.totals(), [100, 20]);
}

#[test]
fn missing_archive_move_and_replacement_keep_history() {
    let f = setup();
    let input = f.file("old.jsonl");
    append(&input, &[meta("task"), token(100, 1)]);
    f.capture();
    let archived = f.home.join("archived_sessions");
    fs::create_dir(&archived).unwrap();
    let moved = archived.join("new.jsonl");
    fs::rename(&input, &moved).unwrap();
    assert_eq!(f.capture()["files_archived"], 1);
    assert_eq!(f.totals(), [100]);
    replace(&moved, &[token(150, 2)]);
    f.capture();
    assert_eq!(f.totals(), [100, 50]);
    assert_eq!(
        f.scalar::<i64>("select count(*) from ledger_generations where status='superseded'"),
        1
    );
    fs::write(&moved, "{}\n").unwrap();
    assert_eq!(f.capture()["file_errors"], 1);
    assert_eq!(f.totals(), [100, 50]);
    fs::remove_file(moved).unwrap();
    assert_eq!(f.capture()["files_missing_retained"], 1);
    assert_eq!(f.totals(), [100, 50]);
}

#[test]
fn structured_fork_replay_uses_parent_project_but_preserves_child_checkout() {
    let f = setup();
    let mut root = meta("root");
    root["payload"]["git"] =
        json!({"repository_url":"git@example.invalid:group/Project.git","branch":"main"});
    append(&f.file("root.jsonl"), &[root, token(70, 1)]);
    let mut child = meta("child");
    child["payload"]["forked_from_id"] = json!("root");
    child["payload"]["source"] = json!({"subagent":{"thread_spawn":{"parent_thread_id":"root"}}});
    append(
        &f.file("child.jsonl"),
        &[
            child,
            token(60, 1),
            token(70, 2),
            json!({"type":"inter_agent_communication_metadata"}),
            json!({"type":"turn_context","payload":{"turn_id":"xyz","collaboration_mode":{"mode":"plan","settings":{"model":"m","reasoning_effort":"high"}}}}),
            token(120, 3),
        ],
    );
    let stats = f.capture();
    assert_eq!(stats["file_errors"], 0, "{stats}");
    assert_eq!(f.totals(), [50, 70]);
    assert_eq!(f.scalar::<i64>("select count(*) from ledger_usage_events e join ledger_contexts using(context_id)
 join ledger_models using(model_id) join ledger_projects using(project_id)
 where task_id='child' and parent_task_id='root' and usage_role='subagent' and project_key='https://example.invalid/group/project'
 and effort='high' and collaboration_mode='plan' and turn_id='xyz' and model_key='m'"),1);
}
