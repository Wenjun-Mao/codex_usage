mod common;
#[path = "common/receipts.rs"]
mod receipts;
use common::*;
use receipts::*;
use serde_json::{Value, json};
use std::fs;

fn failed(n: u32) -> Value {
    let mut row = done(n);
    let item = &mut row["payload"]["item"];
    item["failure"] = json!("PRIVATE");
    item["status"] = json!("failed");
    item["generationId"] = Value::Null;
    row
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
    // No independent backfill existed for either wrapper. A replay
    // must not manufacture new rows even if the reader would deduplicate.
    assert_eq!(f.scalar::<i64>("select count(*) from image_operations"), 4);
    assert_eq!(f.totals(), [100, 20, 30]);
}

// A historical pass can see a completion independently after the language
// writer already attributed it to a wrapper. Both projections are trusted.
fn paired_gap(backfill: Value) -> Fixture {
    let f = setup();
    let (base, page) = f.corpus();
    let head = fs::read(&base).unwrap();
    fs::remove_file(&base).unwrap();
    let mut receipt = done(1);
    receipt["timestamp"] = json!("2026-10-13T01:00:40Z");
    append(&page, &[wrapper("batch"), returned("batch"), receipt]);
    assert_eq!(f.capture()["file_errors"], 0);
    assert_eq!(f.scalar::<i64>("select count(*) from image_operations"), 1);
    backfill_receipt(&f, backfill);
    assert_eq!(f.scalar::<i64>("select count(*) from image_operations"), 2);
    assert_eq!(f.totals(), [30]);
    fs::write(base, head).unwrap();
    append(&page, &[token(180, 6)]);
    f
}

#[test]
fn exact_backfilled_receipt_survives_replay_without_counting_twice() {
    let mut receipt = done(1);
    receipt["timestamp"] = json!("2026-10-13T01:00:40Z");
    let f = paired_gap(receipt);
    assert_eq!(count(&f), json!([1, 1, 0, 1]));
    let result = f.capture();
    assert_eq!(result["rebuilt_files"], 1, "paired image replay: {result}");
    assert_eq!(f.totals(), [100, 20, 30, 30]);
    assert_eq!(count(&f), json!([1, 1, 0, 1]));
    assert_eq!(f.scalar::<i64>("select count(*) from image_operations"), 2);
    assert_eq!(
        f.scalar::<i64>(
            "select count(*) from ledger_image_events a
        join ledger_generations g using(generation_id)
        join ledger_image_events b using(tool_call_id,timestamp_us,kind,turn_id,usage_json)
        where g.status='superseded' and b.generation_id!=a.generation_id"
        ),
        2
    );
    assert_eq!(f.capture()["file_errors"], 0);
    assert_eq!(f.totals(), [100, 20, 30, 30]);
}

#[test]
fn dual_receipt_in_an_earlier_chunk_survives_a_restart() {
    use usage_ingest::{CaptureLimits, capture_with_limits};
    let mut receipt = done(1);
    receipt["timestamp"] = json!("2026-10-13T01:00:40Z");
    let f = paired_gap(receipt);
    append(
        &f.rollout(PAGE),
        &[token(190, 7), token(210, 8), token(220, 9)],
    );
    let mut staged_item = false;
    for _ in 0..16 {
        let limits = CaptureLimits {
            batch_bytes: 2048,
            file_bytes: 520,
        };
        let result = capture_with_limits(&mut f.open(), &f.home, false, limits, &[]).unwrap();
        assert_eq!(result["file_errors"], 0, "{result}");
        assert_eq!(count(&f), json!([1, 1, 0, 1]));
        assert_eq!(f.scalar::<i64>("select count(*) from image_operations"), 2);
        if result["rebuilt_files"] == 1 {
            break;
        }
        assert_eq!(result["staged_files"], 1, "{result}");
        let pending = f.scalar::<String>(
            "select group_concat(value) from schema_meta where key glob 'native-replay-v1:*'",
        );
        assert!(!pending.contains("SECRET") && !pending.contains("PRIVATE"));
        staged_item |= pending.contains("image-item:");
    }
    assert!(staged_item);
    assert_eq!(f.totals(), [100, 20, 30, 30, 10, 20, 10]);
    assert_eq!(
        f.scalar::<i64>("select count(*) from schema_meta where key glob 'native-replay-v1:*'"),
        0
    );
}

#[test]
fn matching_item_identity_alone_cannot_authorize_an_old_receipt() {
    let mut changed = done(1);
    changed["timestamp"] = json!("2026-10-13T01:00:40Z");
    changed["payload"]["item"]["usage"] = json!({"image_output_tokens":42});
    for row in [done(1), changed, done(2)] {
        let f = paired_gap(row);
        let result = f.capture();
        assert_eq!(result["rebuilt_files"], 0, "{result}");
        assert_eq!(result["file_errors"], 1, "{result}");
        assert_eq!(f.state()["history_gap_ordinal"], 5);
        assert_eq!(f.scalar::<i64>("select count(*) from image_operations"), 2);
        assert_eq!(
            f.scalar::<i64>("select count(*) from ledger_generations where status='superseded'"),
            0
        );
    }
}
