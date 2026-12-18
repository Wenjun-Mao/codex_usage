mod common;
use common::*;
use serde_json::{Value, json};
use std::fs;
use usage_ingest::{CaptureLimits, capture_with_limits};

fn batch(f: &Fixture, file_bytes: u64, batch_bytes: u64, preferred: &[String]) -> Value {
    let v = capture_with_limits(
        &mut f.open(),
        &f.home,
        false,
        CaptureLimits {
            file_bytes,
            batch_bytes,
        },
        preferred,
    )
    .unwrap();
    assert!(v["parse_bytes"].as_u64().unwrap() <= batch_bytes);
    assert!(v["history_bytes"].as_u64().unwrap() <= 8 << 20);
    v
}

#[test]
fn small_batches_rotate_and_resume_without_restarting_large_bodies() {
    let f = setup();
    for name in ["a", "b", "c"] {
        let p = f.file(&format!("{name}.jsonl"));
        append(
            &p,
            &[
                meta(name),
                token(20, 1),
                json!({"type":"response_item","payload":{"type":"message","text":"secret".repeat(340)}}),
                token(50, 2),
            ],
        );
    }
    let v = batch(&f, 512, 512, &[f.file("c.jsonl").to_str().unwrap().into()]);
    assert_eq!(v["baseline_pending"], true);
    assert_eq!(v["deferred_files"], 2);
    assert_eq!(
        f.scalar::<String>("select file_key from parser_checkpoints"),
        "c"
    );
    for _ in 0..2 {
        batch(&f, 512, 512, &[]);
    }
    assert_eq!(
        f.scalar::<i64>("select count(*) from parser_checkpoints"),
        3
    );
    assert_eq!(
        f.scalar::<i64>("select count(*) from parser_checkpoints where state_json like '%secret%'"),
        0
    );
    let mut v = Value::Null;
    for _ in 0..24 {
        v = batch(&f, 512, 770, &[]);
        if v["baseline_pending"] == false {
            break;
        }
    }
    assert_eq!(v["baseline_pending"], false, "{v}");
    assert_eq!(v["pending_bytes"], 0);
    assert_eq!(f.totals().iter().sum::<i64>(), 150);
    assert_eq!(f.totals().len(), 6);
    assert_eq!(f.capture()["source_bytes_read"], 0);
}

#[test]
fn no_automatic_loop_for_unterminated_unknown_or_oversized_rows() {
    let f = setup();
    let (base, _) = f.corpus();
    fs::remove_file(base).unwrap();
    let p = f.file("open.jsonl");
    fs::write(&p, "{\"type\":").unwrap();
    assert_eq!(f.capture()["baseline_pending"], false);
    let huge = f.file("huge.jsonl");
    let mut m = meta("huge");
    m["payload"]["padding"] = json!("x".repeat(2000));
    append(&huge, &[m, token(50, 1)]);
    let small = batch(&f, 300, 300, &[]);
    assert_eq!(small["baseline_pending"], false, "{small}");
    assert_eq!(small["file_errors"], 1);
    assert_eq!(f.totals(), [30]);
    assert_eq!(f.capture()["baseline_pending"], false);
    assert_eq!(f.totals(), [30, 50]);
}

#[test]
fn gap_backfill_only_installs_a_complete_replay() {
    let f = setup();
    let (base, page) = f.corpus();
    let original = fs::read(&base).unwrap();
    fs::remove_file(&base).unwrap();
    for i in 6..22 {
        append(&page, &[token(150 + 10 * (i - 5), i as u64)]);
    }
    f.capture();
    let prior = f.totals();
    fs::write(base, original).unwrap();
    let first = batch(&f, 480, 2000, &[]);
    assert_eq!(first["staged_files"], 1, "{first}");
    assert_eq!(first["baseline_pending"], true);
    assert_eq!(
        f.totals().iter().sum::<i64>(),
        prior.iter().sum::<i64>() + 100
    );
    let rev = f.revision();
    let mut db = f.open();
    db.execute_batch("create temp trigger stop before insert on ledger_usage_events begin select raise(abort,'no publish');end").unwrap();
    assert!(usage_ingest::capture(&mut db, &f.home, false).is_err());
    drop(db);
    assert_eq!(rev, f.revision());
    assert_eq!(
        f.scalar::<i64>("select count(*) from ledger_generations where status='superseded'"),
        0
    );
    for _ in 0..20 {
        let v = batch(&f, 480, 2000, &[]);
        assert_eq!(v["file_errors"], 0, "{v}");
        if v["baseline_pending"] == false {
            break;
        }
        assert_eq!(f.totals().iter().sum::<i64>(), 290);
    }
    assert_eq!(f.totals().iter().sum::<i64>(), 310);
    assert_eq!(
        f.scalar::<i64>("select count(*) from schema_meta where key glob 'native-replay-v1:*'"),
        0
    );
    assert!(f.state().get("history_gap_ordinal").is_none());
}

#[test]
fn ordinary_rotation_keeps_old_events_through_interruption_and_rejects_foreign_replacement() {
    let f = setup();
    let p = f.file("rotate.jsonl");
    append(&p, &[meta("task"), token(100, 1)]);
    f.capture();
    let new = f.file("new.tmp");
    append(
        &new,
        &[meta("task"), token(200, 1), token(250, 2), token(300, 3)],
    );
    fs::rename(new, &p).unwrap();
    let v = batch(&f, 400, 400, &[]);
    assert_eq!(v["file_errors"], 1);
    assert_eq!(v["baseline_pending"], true);
    assert_eq!(batch(&f, 400, 400, &[])["staged_files"], 1);
    assert_eq!(f.totals(), [100]);
    let v = f.capture();
    assert_eq!(v["rebuilt_files"], 1, "{v}");
    assert_eq!(f.totals(), [200, 50, 50]);
    assert_eq!(f.scalar::<i64>("select total_tokens from ledger_usage_events join ledger_generations using(generation_id) where status='superseded'"),100);
    let body = fs::read_to_string(&p).unwrap();
    fs::write(p, body.replace("task", "fake")).unwrap();
    f.capture();
    assert_eq!(f.capture()["baseline_pending"], false);
    assert_eq!(f.totals(), [200, 50, 50]);
}

#[test]
fn changed_ancestor_invalidates_warm_descendants_and_requires_replay() {
    let f = setup();
    let (base, _) = f.corpus();
    f.capture();
    let body = fs::read_to_string(&base).unwrap();
    fs::write(&base, body.replace(":100", ":105")).unwrap();
    f.capture();
    let v = f.capture();
    assert_eq!(v["rebuilt_files"], 1, "{v}");
    assert_eq!(v["baseline_pending"], true);
    assert_eq!(
        f.scalar::<i64>(
            "select count(*) from schema_meta where key glob 'history-invalidation-pending:*'"
        ),
        1
    );
    let v = f.capture();
    assert_eq!(v["rebuilt_files"], 1, "{v}");
    assert_eq!(f.totals(), [105, 15, 30]);
    assert_eq!(f.capture()["source_bytes_read"], 0);
}
