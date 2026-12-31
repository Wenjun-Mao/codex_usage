//! Deliberately divergent evidence: requests are controls, not additional
//! charges. Exercise capture, replay and the query rather than a parser mock.
#[path = "../crates/ingest/tests/common/mod.rs"]
mod common;
use common::{append, meta, setup, turn};
use serde_json::{Value, json};
use usage_query::{Selection, Usage, summarize};

const WHEN: &str = "2026-12-28T12:00:00Z";
const MODEL: &str = "gpt-6.3-astra";
fn amounts(n: i64, read: i64, write: i64, out: i64) -> Value {
    json!({"input_tokens":n,"cached_input_tokens":read,"cache_write_input_tokens":write,
        "output_tokens":out,"total_tokens":n+out})
}
fn request(id: &str, t: &Value) -> Value {
    json!({"type":"token_usage_record","timestamp":WHEN,"payload":{"response_id":id,"usage":t}})
}
fn snapshot(total: &Value, last: &Value) -> Value {
    json!({"type":"event_msg","timestamp":WHEN,"payload":{"type":"token_count",
        "info":{"last_token_usage":last,"total_token_usage":total}}})
}
fn run(rows: &[Value]) -> Usage {
    let f = setup();
    let path = f.file("example.jsonl");
    append(&path, &[meta("fixture"), turn("t", MODEL, 1)]);
    append(&path, rows);
    for _ in 0..2 {
        assert_eq!(f.capture()["file_errors"], 0);
    }
    let s = Selection::parse(
        &serde_json::from_value(json!({"range":["all"]})).unwrap(),
        &json!({"timezone":"America/Toronto"}),
        WHEN.parse().unwrap(),
    )
    .unwrap();
    let mut db = f.open();
    let tx = db.transaction().unwrap();
    let prices = usage_account::price_book(&tx).unwrap();
    summarize(&tx, &s, &prices).unwrap()
}
fn check(rows: &[Value], expected: (i64, u64, f64)) {
    let report = run(rows);
    let t = &report.all.total;
    assert_eq!((t.total(), t.responses), (expected.0, expected.1));
    assert!((t.usd - expected.2).abs() < 1e-10);
    assert_eq!(t.unpriced(), 0);
}

#[test]
fn missing_flat_and_rebased_counters_do_not_bill_request_evidence() {
    let a = amounts(100000, 80000, 5000, 2000);
    let b = amounts(10000, 8000, 0, 500);
    let s = snapshot(&a, &a);
    let r = request("B", &b);
    let only_a = (102000, 1, 0.282);
    check(&[request("A", &a)], (0, 0, 0.));
    check(&[s.clone(), r.clone()], only_a);
    check(
        &[
            request("A", &a),
            s.clone(),
            r,
            json!({"type":"compacted","timestamp":WHEN,"payload":{"compaction_response_id":"B"}}),
            snapshot(&a, &amounts(0, 0, 0, 0)),
        ],
        only_a,
    );
    check(&[s.clone(), snapshot(&b, &b)], only_a);
    check(&[snapshot(&a, &Value::Null)], only_a);
    // A reset becomes the baseline for subsequent positive evidence.
    check(
        &[
            s,
            snapshot(&b, &b),
            snapshot(&amounts(20000, 16000, 0, 1000), &b),
        ],
        (112500, 2, 0.3212),
    );
}

#[test]
fn one_snapshot_retains_one_tier_even_with_two_request_records() {
    let a = amounts(100000, 80000, 5000, 2000);
    let b = amounts(10000, 8000, 0, 500);
    let ab = amounts(110000, 88000, 5000, 2500);
    check(
        &[request("A", &a), request("B", &b), snapshot(&ab, &b)],
        (112500, 1, 0.3212),
    );
    let t = amounts(150000, 0, 0, 0);
    let two = snapshot(&amounts(300000, 0, 0, 0), &t);
    check(
        &[request("A", &t), request("B", &t), two.clone()],
        (300000, 1, 4.8),
    );
    check(
        &[
            request("A", &t),
            snapshot(&t, &t),
            request("B", &t),
            two.clone(),
            request("B", &t),
            two,
        ],
        (300000, 2, 2.4),
    );
}

#[test]
fn optional_request_model_does_not_relabel_turn_context_or_duplicate_charges() {
    let a = amounts(5000, 0, 0, 1000);
    for (context, cost) in [(MODEL, 0.080), ("gpt-5.4", 0.0275)] {
        for reported in [None, Some(MODEL), Some("gpt-5.4")] {
            let mut row = request("A", &a);
            if let Some(m) = reported {
                row["payload"]["model"] = json!(m);
            }
            check(
                &[
                    turn("t", context, 2),
                    row.clone(),
                    snapshot(&a, &a),
                    row,
                    snapshot(&a, &a),
                ],
                (6000, 1, cost),
            );
        }
    }
}
