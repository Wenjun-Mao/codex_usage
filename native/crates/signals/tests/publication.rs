mod common;
use common::*;
use serde_json::{Value, json};
use usage_signals::{ImageBatch, verified_prefix};

fn state() -> Value {
    json!({
        "metadata":{"session_id":"alpha","timestamp":"2026-12-17T12:00:00Z","cwd":"/fixture/alpha"},
        "root_session_id":"alpha","current_turn_id":"one","unrelated":"PRIVATE"
    })
}

fn observe(f: &Fixture, batch: &mut ImageBatch, payload: Value) {
    let projection = json!({"type":"response_item","payload":{"type":payload["type"]}});
    let raw = serde_json::to_vec(&json!({"timestamp":"2026-12-17T12:00:01Z",
        "type":"response_item","payload":payload}))
    .unwrap();
    batch.observe(&f.home, &projection, &raw, &state()).unwrap();
}

fn call(id: &str) -> Value {
    json!({"type":"function_call","call_id":id,"name":"image_gen",
        "arguments":json!({"prompt":"PRIVATE","size":"1024x1536","model":"gpt-image-2"}).to_string()})
}

#[test]
fn staged_delta_has_no_contents_and_latest_matching_call_wins() {
    let mut f = Fixture::new();
    f.source("alpha");
    f.language();
    let mut first = ImageBatch::new(&[]).unwrap();
    observe(&f, &mut first, call("a"));
    observe(&f, &mut first, call("b"));
    let pending = first.pending().unwrap();
    let stage = serde_json::to_string(&first).unwrap();
    assert!(!stage.contains("PRIVATE"));
    assert!(!stage.contains("prompt"));
    assert_eq!(pending.len(), 2);
    let mut next = ImageBatch::new(&pending).unwrap();
    observe(
        &f,
        &mut next,
        json!({"type":"function_call_output","call_id":"a",
        "output":{"data":[{"b64_json":"SECRET"},{}],"usage":{"total_tokens":30}}}),
    );
    let mut batch = ImageBatch::default();
    batch.extend(serde_json::from_str(&stage).unwrap());
    batch.extend(next);
    let last = batch.pending().unwrap();
    assert_eq!(last, pending[1..]);
    let generation = f.scalar::<i64>("select generation_id from ledger_generations");
    let tx = f.db.transaction().unwrap();
    tx.execute(
        "update parser_checkpoints set state_json=json_set(state_json,'$.image_capture',json(?))",
        [serde_json::to_string(&last).unwrap()],
    )
    .unwrap();
    batch.publish(&tx, "alpha", generation, None).unwrap();
    tx.commit().unwrap();
    assert_eq!(
        f.scalar::<i64>("select sum(output_count) from ledger_image_events"),
        2
    );
    assert_eq!(f.scalar::<i64>("select count(*) from image_operations"), 2);
    assert_eq!(
        f.scalar::<String>("select outcome from image_operations where tool_call_id='b'"),
        "attempted"
    );
    f.ensure_private();
}

#[test]
fn receipt_refuses_autocommit_wrong_key_offset_guard_and_untrusted_generation() {
    let mut f = Fixture::new();
    let path = f.source("alpha");
    f.language();
    let offset = path.metadata().unwrap().len();
    let generation = f.scalar::<i64>("select generation_id from ledger_generations");
    assert!(verified_prefix(&f.db, "alpha", generation, offset).is_err());
    let tx = f.db.transaction().unwrap();
    assert!(verified_prefix(&tx, "alpha", generation, offset).is_ok());
    assert!(verified_prefix(&tx, "other", generation, offset).is_err());
    assert!(verified_prefix(&tx, "alpha", generation, offset + 1).is_err());
    tx.execute("update parser_checkpoints set boundary_sha256='bad'", [])
        .unwrap();
    assert!(verified_prefix(&tx, "alpha", generation, offset).is_err());
    tx.rollback().unwrap();
    let tx = f.db.transaction().unwrap();
    tx.execute("update ledger_generations set status='superseded'", [])
        .unwrap();
    assert!(verified_prefix(&tx, "alpha", generation, offset).is_err());
}

#[test]
fn bounded_result_resolves_once_and_message_text_is_not_a_call() {
    let f = Fixture::new();
    let mut batch = ImageBatch::default();
    observe(&f, &mut batch, call("a"));
    let mut buf = br#"{"type":"response_item","payload":{"type":"message","call_id":"a","content":"image_gen"#.to_vec();
    buf.resize(4096, b' ');
    batch.prefix(&f.home, &buf, &state()).unwrap();
    assert_eq!(batch.pending().unwrap().len(), 1);
    let mut buf = br#"{"type":"response_item","payload":{"type":"function_call_output","call_id":"a","output":"{\"data\":[{\"b64_json\":\"SECRET"#.to_vec();
    buf.resize(4096, b'a');
    batch.prefix(&f.home, &buf, &state()).unwrap();
    assert!(batch.pending().unwrap().is_empty());
    let data = serde_json::to_string(&batch).unwrap();
    assert!(data.contains("succeeded"));
    assert!(!data.contains("SECRET"));
    assert!(!data.contains("b64_json"));
}
