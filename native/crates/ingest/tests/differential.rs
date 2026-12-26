//! Optional reference run: cargo test -p usage-ingest --test differential -- --ignored
//! The shipped library and default test suite never invoke Python.
mod common;
use common::*;
use serde_json::{Value, json};
#[path = "../../../qualification/reference_process.rs"]
mod reference_process;
use std::{fs, path::Path};

fn oracle(f: &Fixture, path: &Path) -> Value {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .unwrap();
    let out = reference_process::isolated(&f.home, &f.home, None)
        .current_dir(&f.home)
        .env("CODEX_HOME", &f.home)
        .args([
            "-I",
            "-B",
            "-c",
            r#"
import sys, json, dataclasses
from pathlib import Path
sys.path.insert(0,sys.argv[1])
from codex_usage.ledger_schema import open_ledger
from codex_usage.session_cache import refresh_cached_session_data
from codex_usage.ledger_sync import synchronize_parser_workset
from codex_usage.checkpoint_history_contract import supports_history_resume
from codex_usage.session_cache_checkpoints import load_parser_checkpoint
path = Path(sys.argv[2])
with open_ledger(path) as db:
    for row in db.execute("select file_key,path from files"):
        key = row['file_key']
        assert supports_history_resume(db, key), key
        assert load_parser_checkpoint(db,key,Path(row['path'])) is not None
out = refresh_cached_session_data([Path(sys.argv[3])/'sessions'],cache_database_path=path,
    auto_transitions=False,max_workers=1,refresh_storage_metadata=False,
    max_parse_bytes=16*1024**2,max_total_parse_bytes=64*1024**2,defer_full_fallback=True)
synchronize_parser_workset(path)
print(json.dumps(dataclasses.asdict(out.stats)))
"#,
        ])
        .arg(root.join("src"))
        .arg(path)
        .arg(&f.home)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

fn snapshot(db: &rusqlite::Connection) -> Vec<Vec<Value>> {
    [
 "select * from usage_records order by file_key,record_index",
 "select * from session_metadata order by file_key",
 "select file_key,byte_offset,next_record_index,next_candidate_index,source_device,source_inode,head_sha256,boundary_sha256,session_id from parser_checkpoints order by file_key",
 "select * from transition_candidates order by file_key,candidate_index",
 "select * from quota_cache order by file_key,observation_json",
 "select source_key,path,session_dir,storage_state,source_device,source_inode,size_bytes,mtime_ns,is_missing,is_stale,stale_reason,error from ledger_sources order by source_key",
 "select source_key,generation_key,status,captured_size,captured_mtime_ns,head_sha256,boundary_sha256,record_count from ledger_generations join ledger_sources using(source_id) order by source_key,generation_key",
 "select task_id,parent_task_id,usage_role,title,cwd,first_seen_at,last_seen_at from ledger_tasks order by task_id",
 "select source_key,source_record_index,timestamp,timestamp_us,task_id,turn_id,model_key,e.parent_task_id,e.usage_role,
 input_tokens,cached_input_tokens,cache_write_input_tokens,output_tokens,reasoning_output_tokens,total_tokens,
 project_key,label,project_aliases_json,cwd,c.repository_url,git_branch,effort,collaboration_mode
 from ledger_usage_events e join ledger_generations using(generation_id) join ledger_sources using(source_id)
 join ledger_models using(model_id) join ledger_contexts c using(context_id) join ledger_projects using(project_id)
 order by source_key,source_record_index",
 ].into_iter().map(|sql|{
 let mut q=db.prepare(sql).unwrap();
 let n=q.column_count();
 q.query_map([],|r|Ok(Value::Array((0..n).map(|i|match r.get_ref(i).unwrap(){
 rusqlite::types::ValueRef::Integer(n)=>json!(n),
 rusqlite::types::ValueRef::Text(s)=>json!(std::str::from_utf8(s).unwrap()),
 rusqlite::types::ValueRef::Null=>Value::Null,
 _=>panic!("unexpected fixture column type"),
 }).collect()))).unwrap().collect::<rusqlite::Result<_>>().unwrap()
 }).collect()
}

fn equal(f: &Fixture, other: &Path) {
    let a = f.open();
    let b = usage_ledger::open_writer(other).unwrap();
    for (i, (actual, expected)) in snapshot(&a).into_iter().zip(snapshot(&b)).enumerate() {
        assert_eq!(actual.len(), expected.len(), "projection {i}");
        for (x, y) in actual.iter().zip(expected) {
            assert_eq!(*x, y, "projection {i}");
        }
    }
    let state = |db: &rusqlite::Connection| {
        db.prepare("select state_json from parser_checkpoints order by file_key")
            .unwrap()
            .query_map([], |r| {
                let mut v: Value = serde_json::from_str(&r.get::<_, String>(0)?).unwrap();
                // The timing and image stages have their own owners.
                for field in ["speed_state", "image_capture"] {
                    v.as_object_mut().unwrap().shift_remove(field);
                }
                // Python does not publish a Sound turn boundary. Only the
                // closed state may be serialized by the native collector.
                if let Some(flag) = v.as_object_mut().unwrap().shift_remove("audio_turn_closed") {
                    assert_eq!(flag, true);
                }
                v.sort_all_objects();
                Ok(v)
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
    };
    for (x, y) in state(&a).iter().zip(state(&b)) {
        for (k, v) in x.as_object().unwrap() {
            assert_eq!(v, &y[k], "state {k}");
        }
        assert_eq!(*x, y);
    }
}

#[test]
#[ignore = "requires repository Python reference environment"]
fn parity_and_bidirectional_handoff() {
    for gap in [false, true] {
        let f = setup();
        let (base, page) = f.corpus();
        if gap {
            fs::remove_file(&base).unwrap();
        }
        let task = f.file("a.jsonl");
        let mut m = meta("a");
        m["payload"]["git"] =
            json!({"repository_url":"git@example.invalid:team/Foo.git","branch":"feature"});
        append(
            &task,
            &[
                m,
                json!({"type":"turn_context","payload":{"turn_id":"abc","collaboration_mode":{"mode":"plan","settings":{"model":"model","reasoning_effort":"low"}}}}),
                token(75, 2),
                json!({"type":"response_item","timestamp":TIME,"payload":{"type":"function_call","arguments":"{\"workdir\":\"/synthetic/project with spaces\"}"}}),
                token(75, 3),
                token(0, 4),
                token(8, 5),
            ],
        );
        let mut sub = meta("b");
        sub["payload"]["source"] = json!({"subagent":{"thread_spawn":{"parent_thread_id":"a"}}});
        append(&f.file("child.jsonl"), &[sub, token(51, 1)]);
        let other = f.home.join("reference/ledger.sqlite");
        fs::create_dir_all(other.parent().unwrap()).unwrap();
        assert_eq!(oracle(&f, &other)["file_errors"], 0);
        assert_eq!(f.capture()["file_errors"], 0);
        equal(&f, &other);
        append(&page, &[token(198, 6)]);
        append(&task, &[token(13, 6)]);
        let stats = oracle(&f, &f.path);
        assert_eq!(stats["files_appended"], 2, "{stats}");
        let stats = usage_ingest::capture(
            &mut usage_ledger::open_writer(&other).unwrap(),
            &f.home,
            false,
        )
        .unwrap();
        assert_eq!(stats["files_appended"], 2, "{stats}");
        equal(&f, &other);
        append(&page, &[token(206, 7)]);
        assert_eq!(f.capture()["files_appended"], 1);
        let stats = oracle(&f, &other);
        assert_eq!(stats["files_appended"], 1, "{stats}");
        equal(&f, &other);
    }
}

#[test]
#[ignore = "requires repository Python reference environment"]
fn repeated_counters_quota_and_inline_forks() {
    let f = setup();
    let other = f.home.join("comparison/ledger.sqlite");
    fs::create_dir_all(other.parent().unwrap()).unwrap();
    let mut fork = meta("fork");
    fork["payload"]["forked_from_id"] = json!("parent");
    let mut guardian = meta("guardian");
    guardian["payload"]["source"] = json!({"subagent":{"other":"guardian"}});
    guardian["payload"]["session_id"] = json!("parent");
    guardian["payload"]["forked_from_id"] = json!("parent");
    append(
        &f.file("fork.jsonl"),
        &[
            fork.clone(),
            meta("parent"),
            token(10, 1),
            fork,
            token(10, 2),
            token(20, 3),
        ],
    );
    append(
        &f.file("guardian.jsonl"),
        &[
            guardian,
            token(10, 1),
            token(30, 2),
            json!({"type":"inter_agent_communication_metadata"}),
            token(45, 3),
        ],
    );
    let p = f.file("parent.jsonl");
    append(&p, &[meta("parent")]);
    let mut n = 0;
    for batch in 0..3 {
        let mut rows = Vec::new();
        for i in 1..=129 {
            let seq = batch * 129 + i;
            if seq % 17 == 0 {
                rows.push(json!({"type":"event_msg","timestamp":TIME,"payload":{"type":"task_started","turn_id":format!("t{seq}"),"collaboration_mode_kind":"default"}}));
            }
            if seq % 19 == 0 {
                rows.push(turn("t", "new", seq));
            }
            if seq % 23 == 0 {
                n = 0;
            }
            n += (seq * 37) % 7;
            let mut row = token(n as i64, seq);
            row["timestamp"] = json!("2026-10-13T01:00:34.234567-05:00");
            if seq % 11 == 0 {
                row["payload"]["info"]["total_token_usage"] = json!(null);
                row["payload"]["rate_limits"] = json!({"plan_type":"pro","primary":{"used_percent":seq%100,"window_minutes":300}});
            } else {
                row["payload"]["info"]["total_token_usage"] = json!({"input_tokens":n,"cached_input_tokens":n/4,"cache_write_input_tokens":n/3,"output_tokens":n/5,"reasoning_output_tokens":n/10,"total_tokens":n+n/5});
            }
            rows.push(row);
        }
        append(&p, &rows);
        assert_eq!(oracle(&f, &other)["file_errors"], 0);
        assert_eq!(f.capture()["file_errors"], 0);
        equal(&f, &other);
    }
}

#[test]
#[ignore = "requires repository Python reference environment"]
fn cross_writer_rebind() {
    let f = setup();
    let other = f.home.join("comparison/ledger.sqlite");
    fs::create_dir_all(other.parent().unwrap()).unwrap();
    let (base, page) = f.corpus();
    fs::remove_file(base).unwrap();
    assert_eq!(oracle(&f, &other)["file_errors"], 0);
    assert_eq!(f.capture()["file_errors"], 0);
    replace(
        &page,
        &[turn("next", "new", 6), token(160, 7), token(185, 8)],
    );
    let stats = oracle(&f, &f.path);
    assert_eq!(stats["files_appended"], 1, "{stats}");
    let stats = usage_ingest::capture(
        &mut usage_ledger::open_writer(&other).unwrap(),
        &f.home,
        false,
    )
    .unwrap();
    assert_eq!(stats["files_appended"], 1, "{stats}");
    equal(&f, &other);
    append(
        &page,
        &[turn("old", "stale", 3), token(130, 4), token(195, 9)],
    );
    assert_eq!(oracle(&f, &other)["files_appended"], 1);
    assert_eq!(f.capture()["files_appended"], 1);
    equal(&f, &other);
}

#[test]
#[ignore = "requires repository Python reference environment"]
fn many_small_batches_converge_to_python_full_projection() {
    let f = setup();
    let (_, page) = f.corpus();
    let other = f.home.join("reference/ledger.sqlite");
    fs::create_dir_all(other.parent().unwrap()).unwrap();
    let message =
        json!({"type":"response_item","payload":{"type":"message","text":"body".repeat(2300)}});
    append(
        &page,
        &[
            message.clone(),
            token(175, 7),
            turn("next", "m", 8),
            token(181, 9),
        ],
    );
    let task = f.file("other.jsonl");
    append(&task, &[meta("other"), token(80, 1), message, token(92, 2)]);
    assert_eq!(oracle(&f, &other)["file_errors"], 0);
    let mut batches = 0;
    loop {
        let v = usage_ingest::capture_with_limits(
            &mut f.open(),
            &f.home,
            false,
            usage_ingest::CaptureLimits {
                file_bytes: 1037,
                batch_bytes: 1503,
            },
            &[],
        )
        .unwrap();
        assert_eq!(v["file_errors"], 0, "{v}");
        assert!(v["parse_bytes"].as_u64().unwrap() <= 1503);
        batches += 1;
        assert!(batches < 32);
        if v["baseline_pending"] == false {
            break;
        }
    }
    assert!(batches >= 12);
    equal(&f, &other);
}
