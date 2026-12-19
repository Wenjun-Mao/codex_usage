mod common;
use common::*;
use serde_json::{Value, json};
use std::fs;

fn wrapper(id: &str) -> Value {
    json!({"type":"response_item","timestamp":TIME,"payload":{
        "type":"custom_tool_call","name":"exec","call_id":id,
        "input":"await Promise.all(batch.map(async spec => await tools.image_gen__imagegen({prompt:spec})))"}})
}

fn returned(id: &str) -> Value {
    json!({"type":"response_item","timestamp":TIME,"payload":{
        "type":"custom_tool_call_output","call_id":id,"output":"script running"}})
}

fn item_id(n: u32) -> String {
    format!("exec-abcdef01-1234-4567-89ab-{n:012}")
}

fn done(n: u32) -> Value {
    json!({"type":"event_msg","timestamp":TIME,"payload":{"type":"item_completed",
        "thread_id":THREAD,"turn_id":"turn","item":{"type":"Extension","kind":"image_gen.generation",
        "status":"completed","failure":null,"id":item_id(n),"generationId":format!("abcd1234-1234-4321-9876-{n:012}"),
        "savedPath":"PRIVATE","result":"SECRET","revisedPrompt":"SECRET",
        "inputImages":[{"path":"PRIVATE","sha256":"SECRET"}]}}})
}

fn failed(n: u32) -> Value {
    let mut row = done(n);
    let item = &mut row["payload"]["item"];
    item["failure"] = json!("PRIVATE");
    item["status"] = json!("failed");
    item["generationId"] = Value::Null;
    row
}

fn count(f: &Fixture) -> Value {
    f.scalar(&format!(
        "select json_array(count(*),sum(output_count),sum(outcome='failed'),
              sum(json_extract(usage_json,'$.reference_count'))) from ({})",
        usage_ledger::TRUSTED_IMAGES
    ))
}

#[test]
fn wrapper_parallel_results_across_restarts_and_failure_without_output() {
    let f = setup();
    let page = f.rollout(THREAD);
    append(
        &page,
        &[
            meta(THREAD),
            turn("turn", "gpt-6.3-astra", 1),
            token(100, 2),
            wrapper("batch"),
            returned("batch"),
            done(1),
        ],
    );
    assert_eq!(f.capture()["file_errors"], 0);
    assert_eq!(count(&f), json!([1, 1, 0, 1]));
    append(&page, &[done(2), done(3), done(4)]);
    assert_eq!(f.capture()["file_errors"], 0);
    assert_eq!(count(&f), json!([4, 4, 0, 4]));
    append(
        &page,
        &[
            wrapper("failed"),
            returned("failed"),
            failed(5),
            wrapper("large"),
            returned("large"),
        ],
    );
    let mut others = (6..=20).map(done).collect::<Vec<_>>();
    others[2]["payload"]["item"]["result"] = json!("Y".repeat(1024 * 1024));
    append(&page, &others);
    assert_eq!(f.capture()["file_errors"], 0);
    assert_eq!(count(&f), json!([20, 19, 1, 20]));
    assert_eq!(
        f.scalar::<i64>("select sum(output_count) from ledger_image_events where outcome='failed'"),
        0
    );
    let mut duplicate = done(4);
    duplicate["timestamp"] = json!("2026-10-15T01:00:00Z");
    append(&page, &[duplicate, done(1)]);
    assert_eq!(f.capture()["file_errors"], 0);
    f.capture();
    assert_eq!(count(&f), json!([20, 19, 1, 20]));
    assert_eq!(
        f.scalar::<i64>(&format!(
            "select count(*) from ({}) where timestamp >= '2026-10-14'",
            usage_ledger::TRUSTED_IMAGES
        )),
        0
    );
    assert_eq!(f.totals(), [100]);
    for table in ["image_operations", "ledger_image_events"] {
        assert_eq!(f.scalar::<i64>(&format!("select count(*) from {table} where usage_json like '%SECRET%'
          or usage_json like '%PRIVATE%' or evidence_json like '%SECRET%' or evidence_json like '%PRIVATE%'")),0);
    }
}

#[test]
fn returned_png_then_typed_receipt_counts_once_and_preserves_partial_metering() {
    let f = setup();
    let page = f.rollout(THREAD);
    let mut rows = vec![meta(THREAD), turn("turn", "gpt-6.3-astra", 1)];
    for n in 1..=3 {
        let call = format!("call-{n}");
        let mut result = returned(&call);
        result["payload"]["output"] = json!(format!("output_hint: {}.png", item_id(n)));
        match n {
            2 => result["payload"]["usage"] = json!({"text_input_tokens":0}),
            3 => result["payload"]["padding"] = json!("x".repeat(5000)),
            _ => {}
        }
        rows.extend([wrapper(&call), result]);
    }
    append(&page, &rows);
    assert_eq!(f.capture()["file_errors"], 0);
    assert_eq!(count(&f), json!([3, 3, 0, null]));
    append(&page, &[done(1), done(2), done(3)]);
    assert_eq!(f.capture()["file_errors"], 0);
    assert_eq!(count(&f), json!([3, 3, 0, 2]));
    assert_eq!(
        f.scalar::<i64>(&format!(
            "select count(*) from ({}) where json_extract(usage_json,'$.text_input_tokens')=0",
            usage_ledger::TRUSTED_IMAGES
        )),
        1
    );
}

#[test]
fn only_owner_bound_terminal_receipts_count_without_a_wrapper() {
    let f = setup();
    let page = f.rollout(THREAD);
    let mut rows = vec![meta(THREAD), turn("turn", "gpt-6.3-astra", 1)];
    for (key, replacement) in [
        ("thread_id", json!(PAGE)),
        ("turn_id", json!("other")),
        ("turn_id", Value::Null),
        ("item/status", json!("in_progress")),
        ("item/id", json!("../../exec-private")),
        ("item/kind", json!("other")),
        ("item/type", json!("message")),
    ] {
        let mut event = done(1);
        *event.pointer_mut(&format!("/payload/{key}")).unwrap() = replacement;
        rows.push(event);
    }
    let mut valid = done(2);
    valid["payload"]["item"]["inputImages"] = Value::Null;
    rows.push(valid);
    append(&page, &rows);
    assert_eq!(f.capture()["file_errors"], 0);
    assert_eq!(count(&f), json!([1, 1, 0, 0]));
}

fn legacy(f: &Fixture, id: &str) {
    let db = f.open();
    for table in ["ledger_image_events", "image_operations"] {
        db.execute(
            &format!("delete from {table} where tool_call_id like 'image-item:%'"),
            [],
        )
        .unwrap();
        db.execute(&format!("update {table} set usage_json=json_remove(usage_json,'$.reference_count','$.image_item_hash'),
            output_count=1 where tool_call_id=?"),[id]).unwrap();
    }
}

#[test]
fn legacy_ambiguous_owner_rechecked_once_without_repricing_or_recounting() {
    let f = setup();
    let page = f.rollout(THREAD);
    let dir = f.home.join("generated_images").join(THREAD);
    fs::create_dir_all(&dir).unwrap();
    for i in 1..=4 {
        let mut buf = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        buf.extend(1122u32.to_be_bytes());
        buf.extend(1402u32.to_be_bytes());
        fs::write(dir.join(format!("{}.png", item_id(i))), buf).unwrap();
    }
    append(
        &page,
        &[
            meta(THREAD),
            turn("turn", "gpt-6.3-astra", 1),
            token(100, 2),
            wrapper("batch"),
            returned("batch"),
            done(1),
            done(2),
            done(3),
            done(4),
        ],
    );
    f.capture();
    legacy(&f, "batch");
    f.open().execute("insert or replace into ledger_meta values ('image_backfill_state_v1',?)",
        [json!({"version":1,"unavailable":{(THREAD):"ambiguous"},"status":"partial","tasks_total":1})]).unwrap();
    assert_eq!(count(&f), json!([1, 1, 0, null]));
    usage_signals::recover(&mut f.open(), &f.home).unwrap();
    assert_eq!(count(&f), json!([4, 4, 0, 4]));
    let rev = f.revision();
    usage_signals::recover(&mut f.open(), &f.home).unwrap();
    assert_eq!(f.revision(), rev);
    assert_eq!(f.totals(), [100]);
    assert_eq!(f.scalar::<i64>("select count(*) from ledger_image_events where output_width=1122 and output_height=1402"),4);
}

#[test]
fn gap_repair_enriches_legacy_metadata_without_dropping_settlements() {
    let f = setup();
    let (base, page) = f.corpus();
    let head = fs::read(&base).unwrap();
    fs::remove_file(&base).unwrap();
    append(
        &page,
        &[
            wrapper("batch"),
            done(1),
            done(2),
            done(3),
            wrapper("fail"),
            failed(4),
        ],
    );
    assert_eq!(f.capture()["file_errors"], 0);
    legacy(&f, "batch");
    legacy(&f, "fail");
    fs::write(base, head).unwrap();
    let result = f.capture();
    assert_eq!(result["file_errors"], 0, "{result}");
    assert_eq!(result["rebuilt_files"], 1, "{result}");
    assert_eq!(count(&f), json!([4, 3, 1, 4]));
    assert_eq!(f.totals(), [100, 20, 30]);
}
