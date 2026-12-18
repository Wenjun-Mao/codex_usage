//! Synthetic evidence regressions. Only the explicitly opted-in oracle
//! tests invoke Python; the other tests run as part of the native suite.
mod common;
use common::{Fixture, append};
use serde_json::{Value, json};
#[path = "../../../qualification/reference_process.rs"]
mod reference_process;
use std::{fs, path::PathBuf};

fn session(f: &Fixture) -> Value {
    json!({"type":"session_meta","timestamp":"2026-10-08T12:00:00Z",
        "payload":{"id":"review","cwd":f.home,"git":{"repository_url":"https://example.invalid/local"}}})
}

fn usage(n: i64) -> Value {
    json!({"type":"event_msg","timestamp":"2026-10-08T12:00:03Z","payload":{
        "type":"token_count","info":{"total_token_usage":{
            "input_tokens":n,"output_tokens":0,"total_tokens":n}}}})
}

fn total(f: &Fixture) -> i64 {
    f.scalar(
        "select coalesce(sum(total_tokens),0) from ledger_usage_events
        join ledger_generations using(generation_id) where status='trusted'",
    )
}

// Same product entry points as the ingest differential suite. No CLI or service.
fn python(f: &Fixture, fresh: bool, expected: i64) {
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .unwrap();
    let db = if fresh {
        "other/db.sqlite3"
    } else {
        "ledger/db.sqlite3"
    };
    let out = reference_process::isolated(&f.home, &f.home, None)
        .current_dir(&f.home)
        .env("CODEX_HOME", &f.home)
        .args(["-I","-B","-c",r#"
import sys
from pathlib import Path
sys.path.insert(0,sys.argv[1])
from codex_usage.ledger_schema import open_ledger
from codex_usage.session_cache import refresh_cached_session_data
from codex_usage.ledger_sync import synchronize_parser_workset
p = Path(sys.argv[2])
with open_ledger(p):
    pass
r = refresh_cached_session_data([Path.cwd()/'sessions'], cache_database_path=p,
    auto_transitions=False,max_workers=1,refresh_storage_metadata=False,
    max_parse_bytes=16*1024**2,max_total_parse_bytes=64*1024**2,defer_full_fallback=True)
synchronize_parser_workset(p)
with open_ledger(p) as db:
    assert not r.stats.file_errors
    print(db.execute(
      "select sum(total_tokens) from ledger_usage_events join ledger_generations using(generation_id) where status='trusted'"
    ).fetchone()[0])
"#])
        .arg(repo.join("src"))
        .arg(f.home.join(db))
        .output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8(out.stdout).unwrap().trim(),
        expected.to_string()
    );
}

#[test]
fn valid_long_header() {
    valid_long_header_case(false);
}

fn valid_long_header_case(oracle: bool) {
    let mut f = Fixture::new();
    let p = f.home.join("sessions/rollout-review.jsonl");
    let mut header = session(&f);
    header["payload"]["base_instructions"] = json!({"text":"X".repeat(70000)});
    append(&p, &[header, usage(100)]);
    if oracle {
        python(&f, true, 100);
    }
    for _ in 0..2 {
        f.language();
        eprintln!("header: {}", f.scalar::<String>("select error from files"));
    }
    assert_eq!(total(&f), 100);
}

#[test]
fn repaired_suffix() {
    repaired_suffix_case(false);
}

fn repaired_suffix_case(oracle: bool) {
    let mut f = Fixture::new();
    let p = f.home.join("sessions/rollout-review.jsonl");
    append(&p, &[session(&f), usage(100)]);
    f.language();
    assert_eq!(total(&f), 100);
    let end = p.metadata().unwrap().len();
    append(&p, &[usage(-1)]);
    f.language();
    eprintln!("initial: {}", f.scalar::<String>("select error from files"));
    fs::OpenOptions::new()
        .write(true)
        .open(&p)
        .unwrap()
        .set_len(end)
        .unwrap();
    append(&p, &[usage(120)]);
    for n in [140, 160] {
        f.reopen();
        append(&p, &[usage(n)]);
        f.language();
        eprintln!("retry: {}", f.scalar::<String>("select error from files"));
    }
    if oracle {
        python(&f, true, 160);
    }
    assert_eq!(total(&f), 160);
}

#[test]
fn outside_marked_tree() {
    let outside = tempfile::tempdir().unwrap();
    fs::create_dir(outside.path().join(".git")).unwrap();
    fs::write(
        outside.path().join(".git/config"),
        "[remote \"origin\"]\n url = https://example.invalid/canary.git\n",
    )
    .unwrap();
    let mut f = Fixture::new();
    fs::write(f.home.join(".codex-usage-sandbox"), "codex-usage-test-v1\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&f.home, fs::Permissions::from_mode(0o700)).unwrap();
        fs::set_permissions(
            f.home.join(".codex-usage-sandbox"),
            fs::Permissions::from_mode(0o600),
        )
        .unwrap();
    }
    let p = f.home.join("sessions/rollout-review.jsonl");
    let mut header = session(&f);
    header["payload"]["cwd"] = json!(outside.path());
    header["payload"]["git"] = Value::Null;
    append(&p, &[header, usage(100)]);
    f.language();
    assert_ne!(
        f.scalar::<String>("select project_key from usage_records"),
        "https://example.invalid/canary"
    );
}

#[test]
#[ignore = "requires repository Python reference environment"]
fn image_result_after_handoff() {
    let mut f = Fixture::new();
    let p = f.home.join("sessions/rollout-review.jsonl");
    append(
        &p,
        &[
            session(&f),
            json!({"type":"response_item","timestamp":"2026-10-08T12:00:01Z",
        "payload":{"type":"function_call","name":"image_gen","call_id":"call-1",
        "arguments":json!({"model":"gpt-image-2","size":"1024x1024","quality":"high"}).to_string()}}),
        ],
    );
    f.capture();
    assert_eq!(
        f.scalar::<String>("select outcome from ledger_image_events"),
        "attempted"
    );
    eprintln!(
        "pending in shared checkpoint: {}",
        f.scalar::<i64>(
            "select json_array_length(state_json,'$.image_capture') from parser_checkpoints"
        )
    );
    f.db.close().unwrap();
    f.db = rusqlite::Connection::open_in_memory().unwrap();
    append(
        &p,
        &[
            json!({"timestamp":"2026-10-08T12:00:02Z","type":"response_item","payload":{
        "type":"function_call_output","call_id":"call-1","output":json!({
            "model":"gpt-image-2","data":[{},{}],"usage":{"text_input_tokens":10,
            "cached_text_input_tokens":0,"image_input_tokens":0,"cached_image_input_tokens":0,
            "image_output_tokens":20,"total_tokens":30}}).to_string()}}),
            usage(100),
        ],
    );
    python(&f, true, 100);
    python(&f, false, 100);
    f.reopen();
    assert_eq!(total(&f), 100);
    let handoff = f.scalar::<String>("select outcome from ledger_image_events");
    f.capture();
    eprintln!(
        "after returning to Rust: {}",
        f.scalar::<String>("select outcome from ledger_image_events")
    );
    assert_eq!(handoff, "succeeded");
    assert_eq!(
        f.scalar::<String>("select outcome from ledger_image_events"),
        handoff
    );
    assert_eq!(
        f.scalar::<i64>("select sum(output_count) from ledger_image_events"),
        2
    );
}

#[test]
fn replacement_between_language_and_signals() {
    let mut f = Fixture::new();
    let p = f.home.join("sessions/rollout-review.jsonl");
    append(
        &p,
        &[
            session(&f),
            usage(100),
            json!({"timestamp":"2026-10-08T12:00:02Z",
        "type":"response_item","payload":{"type":"image_generation_call","id":"output-1",
        "model":"gpt-image-2","status":"completed","data":[{}],"usage":{
            "image_output_tokens":20,"total_tokens":30,"text_input_tokens":10,
            "cached_text_input_tokens":0,"image_input_tokens":0,"cached_image_input_tokens":0}}}),
        ],
    );
    let outputs = |f: &Fixture| {
        f.scalar::<i64>("select coalesce(sum(output_count),0)
        from ledger_image_events join ledger_generations using(generation_id) where status='trusted'")
    };
    f.capture();
    assert_eq!(outputs(&f), 1);
    let new = p.with_extension("other");
    fs::copy(&p, &new).unwrap();
    fs::rename(new, &p).unwrap();
    f.language();
    eprintln!("trusted after language: {}", outputs(&f));
    fs::remove_file(&p).unwrap();
    f.reopen();
    for _ in 0..2 {
        f.capture();
        eprintln!(
            "outputs: {} cached: {} coverage: {}",
            outputs(&f),
            f.scalar::<i64>("select count(*) from image_operations"),
            f.images()
        );
    }
    assert_eq!(total(&f), 100);
    assert_eq!(outputs(&f), 1);
}

#[test]
fn numeric_quota() {
    numeric_quota_case(false);
}

fn numeric_quota_case(oracle: bool) {
    let mut f = Fixture::new();
    let p = f.home.join("sessions/rollout-review.jsonl");
    let mut point = usage(100);
    point["timestamp"] = json!(1791460800000_i64);
    point["payload"]["rate_limits"] = json!({"plan_type":"pro","primary":{
        "used_percent":25,"window_minutes":300,"resets_at":1791468800}});
    append(&p, &[session(&f), point]);
    if oracle {
        python(&f, true, 100);
    }
    f.language();
    assert_eq!(total(&f), 100);
    assert_eq!(f.scalar::<i64>("select count(*) from quota_cache"), 1);
}

#[test]
fn fork_header_parser_limit() {
    fork_header_parser_limit_case(false);
}

fn fork_header_parser_limit_case(oracle: bool) {
    let mut f = Fixture::new();
    let p = f.home.join("sessions/rollout-review.jsonl");
    let mut header = session(&f);
    header["payload"]["forked_from_id"] = json!("parent");
    header["payload"]["extra"] = extra();
    append(&p, &[header, usage(100), usage(120)]);
    if oracle {
        python(&f, true, 20);
    }
    let stats = usage_ingest::capture(&mut f.db, &f.home, false).unwrap();
    eprintln!(
        "fork errors: {} pending: {} charged: {}",
        stats["file_errors"],
        stats["pending_bytes"],
        total(&f)
    );
    assert_eq!(stats["file_errors"], 0);
    assert_eq!(total(&f), 20);
}

fn extra() -> Value {
    let mut value = Value::Null;
    for _ in 0..130 {
        value = Value::Array(vec![value]);
    }
    value
}

#[test]
fn turn_parser_limit() {
    turn_parser_limit_case(false);
}

fn turn_parser_limit_case(oracle: bool) {
    let mut f = Fixture::new();
    let p = f.home.join("sessions/rollout-review.jsonl");
    append(
        &p,
        &[
            session(&f),
            json!({"type":"turn_context","payload":{"model":"gpt-5.4","turn_id":"a"}}),
            usage(100),
            json!({"type":"turn_context","payload":{"model":"gpt-6.2-sol","turn_id":"b","extra":extra()}}),
            usage(120),
        ],
    );
    if oracle {
        python(&f, true, 120);
    }
    let stats = usage_ingest::capture(&mut f.db, &f.home, false).unwrap();
    eprintln!(
        "turn errors: {} pending: {}",
        stats["file_errors"], stats["pending_bytes"]
    );
    assert_eq!(stats["file_errors"], 0);
    assert_eq!(total(&f), 120);
    {
        assert_eq!(
            f.scalar::<String>(
                "select model_key from ledger_usage_events
            join ledger_models using(model_id) where source_record_index=1"
            ),
            "gpt-6.2-sol"
        );
    }
}

#[test]
#[ignore = "requires repository Python reference environment"]
fn replay_totals_match_independent_writer() {
    valid_long_header_case(true);
    repaired_suffix_case(true);
    numeric_quota_case(true);
    fork_header_parser_limit_case(true);
    turn_parser_limit_case(true);
}
