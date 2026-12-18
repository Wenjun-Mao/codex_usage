mod common;
use common::*;
use serde_json::{Value, json};
#[path = "../../../qualification/reference_process.rs"]
mod reference_process;
use std::{fs, path::Path};

fn invocation(id: &str) -> Value {
    json!({"type":"response_item","timestamp":"2026-10-08T12:00:01Z",
        "payload":{"type":"function_call","name":"image_gen","call_id":id,
        "arguments":json!({"prompt":"PRIVATE","model":"gpt-image-2","size":"1024x1024",
            "quality":"high"}).to_string()}})
}

fn result(id: &str) -> Value {
    json!({"timestamp":"2026-10-08T12:00:02Z","type":"response_item","payload":{
        "type":"function_call_output","call_id":id,"output":json!({
            "model":"gpt-image-2","data":[{"b64_json":"SECRET"},{}],"usage":{"text_input_tokens":10,
            "cached_text_input_tokens":0,"image_input_tokens":0,"cached_image_input_tokens":0,
            "image_output_tokens":20,"total_tokens":30}}).to_string()}})
}

fn direct() -> Value {
    json!({"timestamp":"2026-10-08T12:00:02Z","type":"response_item",
        "payload":{"type":"image_generation_call","id":"output-1","model":"gpt-image-2",
        "status":"completed","data":[{}],"usage":{"image_output_tokens":20,"total_tokens":30,
        "text_input_tokens":10,"cached_text_input_tokens":0,"image_input_tokens":0,
        "cached_image_input_tokens":0}}})
}

fn usage() -> Value {
    json!({"type":"event_msg","timestamp":"2026-10-08T12:00:03Z","payload":{
        "type":"token_count","info":{"total_token_usage":{
            "input_tokens":100,"output_tokens":0,"total_tokens":100}}}})
}

fn pending(f: &Fixture) -> Value {
    let v: Value = f.scalar("select state_json from parser_checkpoints");
    assert!(!v.to_string().contains("PRIVATE"));
    assert!(!v.to_string().contains("SECRET"));
    v["image_capture"].clone()
}

fn output(f: &Fixture) -> i64 {
    f.scalar(
        "select coalesce(sum(output_count),0) from ledger_image_events
        join ledger_generations using(generation_id) where status='trusted'",
    )
}

fn rotate(path: &Path) {
    let tmp = path.with_extension("other");
    fs::copy(path, &tmp).unwrap();
    fs::rename(tmp, path).unwrap();
}

#[test]
fn incomplete_result_keeps_pending_call_until_the_row_is_admitted() {
    use std::io::Write;
    let mut f = Fixture::new();
    let path = f.source("partial");
    append(&path, &[invocation("split")]);
    let boundary = path.metadata().unwrap().len();
    let bytes = serde_json::to_vec(&result("split")).unwrap();
    let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
    file.write_all(&bytes[..bytes.len() - 5]).unwrap();
    f.language();
    assert_eq!(
        f.scalar::<i64>("select byte_offset from parser_checkpoints"),
        boundary as i64
    );
    assert_eq!(pending(&f)[0]["tool_call_id"], "split");
    assert_eq!(output(&f), 0);
    file.write_all(&bytes[bytes.len() - 5..]).unwrap();
    file.write_all(b"\n").unwrap();
    f.reopen();
    f.language();
    assert_eq!(pending(&f), json!([]));
    assert_eq!(output(&f), 2);
}

#[test]
fn rotation_never_promotes_parser_cache_in_place_of_trusted_facts() {
    let mut f = Fixture::new();
    let path = f.source("cached");
    append(&path, &[direct()]);
    f.capture();
    f.db.execute(
        "update image_operations set tool_call_id='untrusted',output_count=99",
        [],
    )
    .unwrap();
    rotate(&path);
    f.language();
    assert_eq!(output(&f), 1);
    assert_eq!(
        f.scalar::<String>("select tool_call_id from image_operations"),
        "output-1"
    );
    assert_eq!(
        f.scalar::<i64>("select output_count from image_operations"),
        1
    );
}

#[test]
fn failed_historical_recovery_does_not_destroy_cache_or_show_complete_coverage() {
    let mut f = Fixture::new();
    let path = f.source("missing");
    append(&path, &[direct()]);
    f.capture();
    // Reproduce an older native writer interrupted between the two commits.
    f.db.execute_batch("UPDATE ledger_generations SET status='superseded';
        INSERT INTO ledger_generations(source_id,generation_key,generation_number,status,captured_size,
            captured_mtime_ns,head_sha256,boundary_sha256,record_count,captured_at)
        SELECT source_id,'replacement',2,'trusted',captured_size,captured_mtime_ns,head_sha256,
            boundary_sha256,record_count,captured_at FROM ledger_generations").unwrap();
    fs::remove_file(path).unwrap();
    f.reopen();
    for _ in 0..2 {
        f.recover();
        assert_eq!(f.images()["status"], "partial");
        assert_eq!(
            f.scalar::<i64>("select sum(output_count) from image_operations"),
            1
        );
        assert_eq!(output(&f), 0);
    }
}

#[test]
fn rotation_is_atomic_before_recovery_even_when_source_then_disappears() {
    let mut f = Fixture::new();
    let path = f.source("review");
    append(&path, &[usage(), direct()]);
    f.capture();
    assert_eq!(output(&f), 1);
    rotate(&path);
    f.language();
    assert_eq!(output(&f), 1);
    assert_eq!(
        f.scalar::<i64>("select count(*) from ledger_image_events"),
        2
    );
    fs::remove_file(path).unwrap();
    f.reopen();
    for _ in 0..2 {
        f.capture();
        assert_eq!(output(&f), 1);
        assert_eq!(
            f.scalar::<i64>("select sum(output_count) from image_operations"),
            1
        );
        assert_eq!(
            f.scalar::<i64>(
                "select sum(total_tokens) from ledger_usage_events
            join ledger_generations using(generation_id) where status='trusted'"
            ),
            100
        );
    }
}

#[test]
fn rotated_suffix_settles_only_its_matching_call_before_recovery() {
    let mut f = Fixture::new();
    let path = f.source("split");
    append(
        &path,
        &[direct(), invocation("first"), invocation("second")],
    );
    f.language();
    assert_eq!(pending(&f).as_array().unwrap().len(), 2);
    rotate(&path);
    append(&path, &[result("second"), usage()]);
    f.language();
    let v = pending(&f);
    assert_eq!(v.as_array().unwrap().len(), 1);
    assert_eq!(v[0]["tool_call_id"], "first");
    assert_eq!(output(&f), 3);
    assert_eq!(
        f.scalar::<i64>(
            "select count(*) from ledger_image_events
            join ledger_generations using(generation_id) where status='superseded'
            and outcome='attempted'"
        ),
        2
    );
    f.reopen();
    append(&path, &[result("first")]);
    f.language();
    assert_eq!(pending(&f), json!([]));
    assert_eq!(output(&f), 5);
    let rev = f.revision();
    f.recover();
    assert_eq!(output(&f), 5);
    assert_eq!(f.revision(), rev);
    f.ensure_private();
}

#[test]
fn image_write_failure_rolls_back_language_and_shared_checkpoint() {
    let mut f = Fixture::new();
    let path = f.source("transaction");
    append(&path, &[invocation("first")]);
    f.capture();
    let before = pending(&f);
    let rev = f.revision();
    let generation: i64 = f.scalar("select generation_id from ledger_generations");
    f.db.execute_batch(
        "create temp trigger refuse before insert on ledger_image_events
        begin select raise(abort, 'synthetic rollback'); end;",
    )
    .unwrap();
    rotate(&path);
    append(&path, &[result("first"), usage()]);
    assert!(usage_ingest::capture(&mut f.db, &f.home, false).is_err());
    assert_eq!(f.revision(), rev);
    assert_eq!(pending(&f), before);
    assert_eq!(
        f.scalar::<i64>("select count(*) from ledger_usage_events"),
        0
    );
    assert_eq!(
        f.scalar::<i64>("select generation_id from ledger_generations where status='trusted'"),
        generation
    );
    f.reopen();
    f.capture();
    assert_eq!(output(&f), 2);
    assert_eq!(pending(&f), json!([]));
}

// Optional reference run. Neither the shipped crate nor default tests invoke Python.
fn python(f: &mut Fixture) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .unwrap();
    f.db = rusqlite::Connection::open_in_memory().unwrap();
    let response = reference_process::isolated(&f.home, &f.home, None)
        .current_dir(&f.home)
        .env("CODEX_HOME", &f.home)
        .args([
            "-I",
            "-B",
            "-c",
            r#"
import sys
from pathlib import Path
sys.path.insert(0,sys.argv[1])
from codex_usage.ledger_schema import open_ledger
from codex_usage.session_cache import refresh_cached_session_data
from codex_usage.ledger_sync import synchronize_parser_workset
from codex_usage.session_cache_checkpoints import load_parser_checkpoint
p = Path.cwd()/'ledger'/'db.sqlite3'
with open_ledger(p) as db:
    for key, path in db.execute("select file_key,path from files"):
        assert load_parser_checkpoint(db,key,Path(path)) is not None
r = refresh_cached_session_data([Path.cwd()/'sessions'],cache_database_path=p,
    auto_transitions=False,max_workers=1,refresh_storage_metadata=False,
    max_parse_bytes=16*1024**2,max_total_parse_bytes=64*1024**2,defer_full_fallback=True)
assert r.stats.file_errors == 0, r.stats
synchronize_parser_workset(p)
"#,
        ])
        .arg(root.join("src"))
        .output()
        .unwrap();
    assert!(
        response.status.success(),
        "{}",
        String::from_utf8_lossy(&response.stderr)
    );
    f.reopen();
}

#[test]
#[ignore = "optional isolated Python reference"]
fn cross_writer_exact_pending_and_settled_usage_both_directions() {
    let mut checkpoints = vec![];
    let mut results = vec![];
    for python_first in [true, false] {
        let mut f = Fixture::new();
        let path = f.source("review");
        append(&path, &[invocation("call-1")]);
        if python_first {
            python(&mut f);
        } else {
            f.capture();
        }
        let v = pending(&f);
        assert_eq!(v[0]["tool_call_id"], "call-1");
        checkpoints.push(v);
        append(&path, &[result("call-1"), usage()]);
        if python_first {
            f.language();
        } else {
            python(&mut f);
        }
        assert_eq!(pending(&f), json!([]));
        assert_eq!(output(&f), 2);
        assert_eq!(
            f.scalar::<i64>("select sum(total_tokens) from ledger_usage_events"),
            100
        );
        let v: Value = f.scalar(
            "select json_array(tool_call_id,timestamp,timestamp_us,task_id,
            root_task_id,usage_role,turn_id,kind,outcome,output_count,output_width,output_height,
            output_format,quality,model_family,model_variant,model_raw_identity,
            json(evidence_json),json(usage_json)) from ledger_image_events",
        );
        assert_eq!(v[18]["image_output_tokens"], 20);
        results.push(v);
        f.capture();
        assert_eq!(output(&f), 2);
        f.ensure_private();
    }
    assert_eq!(checkpoints[0], checkpoints[1]);
    assert_eq!(results[0], results[1]);
}

#[test]
#[ignore = "optional isolated Python reference"]
fn python_gap_native_rebuild_then_python_suffix() {
    let mut f = Fixture::new();
    let task = "11111111-1111-4111-8111-111111111111";
    let id = "22222222-2222-4222-8222-222222222222";
    let stem = format!("sessions/rollout-2026-10-08T12-00-00-{task}");
    let base = f.home.join(format!("{stem}.jsonl"));
    let page = f.home.join(format!("{stem}_{id}.jsonl"));
    let header = |ord, parent: Value| {
        json!({"type":"session_meta","ordinal":ord,
        "timestamp":"2026-10-08T12:00:00Z","payload":{"id":task,"history_mode":"paginated",
        "history_base":parent,"cwd":"/synthetic/project"}})
    };
    let tokens = |ord, n| {
        json!({"type":"event_msg","timestamp":"2026-10-08T12:00:03Z",
        "ordinal":ord,"payload":{"type":"token_count","info":{"total_token_usage":{
        "input_tokens":n,"output_tokens":0,"total_tokens":n}}}})
    };
    append(&base, &[header(0, Value::Null), tokens(1, 100)]);
    let original = fs::read(&base).unwrap();
    fs::remove_file(&base).unwrap();
    let parent =
        json!({"thread_id":task,"end_ordinal_exclusive":2,"end_byte_offset":original.len()});
    append(
        &page,
        &[
            header(2, parent),
            tokens(3, 120),
            tokens(4, 150),
            direct(),
            invocation("first"),
            invocation("second"),
        ],
    );
    python(&mut f);
    assert_eq!(output(&f), 1);
    assert_eq!(pending(&f).as_array().unwrap().len(), 2);
    let total = |f: &Fixture| {
        f.scalar::<i64>(
            "select sum(total_tokens) from ledger_usage_events
        join ledger_generations using(generation_id) where status='trusted'",
        )
    };
    assert_eq!(total(&f), 30);
    fs::write(base, original).unwrap();
    append(&page, &[result("first")]);
    let v = usage_ingest::capture(&mut f.db, &f.home, false).unwrap();
    assert_eq!(v["rebuilt_files"], 1, "{v}");
    assert_eq!(total(&f), 150);
    assert_eq!(output(&f), 3);
    append(&page, &[result("second"), tokens(5, 180)]);
    python(&mut f);
    assert_eq!(total(&f), 180);
    assert_eq!(output(&f), 5);
    f.ensure_private();
}
