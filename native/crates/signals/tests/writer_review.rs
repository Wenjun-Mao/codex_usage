//! Synthetic capture regressions on real persisted checkpoints.
mod common;
use common::{Fixture, append};
use serde_json::{Value, json};
use std::fs;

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

#[test]
fn valid_long_header() {
    let mut f = Fixture::new();
    let p = f.home.join("sessions/rollout-review.jsonl");
    let mut header = session(&f);
    header["payload"]["base_instructions"] = json!({"text":"X".repeat(70000)});
    append(&p, &[header, usage(100)]);
    for _ in 0..2 {
        f.language();
    }
    assert_eq!(total(&f), 100);
}

#[test]
fn repaired_suffix() {
    let mut f = Fixture::new();
    let p = f.home.join("sessions/rollout-review.jsonl");
    append(&p, &[session(&f), usage(100)]);
    f.language();
    assert_eq!(total(&f), 100);
    let end = p.metadata().unwrap().len();
    append(&p, &[usage(-1)]);
    f.language();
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
fn image_result_settles_once_after_reopening_the_writer() {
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
    assert_eq!(
        f.scalar::<i64>(
            "select json_array_length(state_json,'$.image_capture') from parser_checkpoints"
        ),
        1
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
    f.reopen();
    f.capture();
    assert_eq!(total(&f), 100);
    let handoff = f.scalar::<String>("select outcome from ledger_image_events");
    f.capture();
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
    let mut f = Fixture::new();
    let p = f.home.join("sessions/rollout-review.jsonl");
    let mut point = usage(100);
    point["timestamp"] = json!(1791460800000_i64);
    point["payload"]["rate_limits"] = json!({"plan_type":"pro","primary":{
        "used_percent":25,"window_minutes":300,"resets_at":1791468800}});
    append(&p, &[session(&f), point]);
    f.language();
    assert_eq!(total(&f), 100);
    assert_eq!(f.scalar::<i64>("select count(*) from quota_cache"), 1);
}

#[test]
fn fork_header_parser_limit() {
    let mut f = Fixture::new();
    let p = f.home.join("sessions/rollout-review.jsonl");
    let mut header = session(&f);
    header["payload"]["forked_from_id"] = json!("parent");
    header["payload"]["extra"] = extra();
    append(&p, &[header, usage(100), usage(120)]);
    let stats = usage_ingest::capture(&mut f.db, &f.home, false).unwrap();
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
    let stats = usage_ingest::capture(&mut f.db, &f.home, false).unwrap();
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
