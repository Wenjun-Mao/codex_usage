//! Check the native timing state directly where the public writer normally
//! derives the trusted record and the streamed projection together.
mod common;
#[path = "../src/encoding.rs"]
#[allow(dead_code)]
mod encoding;
#[path = "../src/timing.rs"]
mod timing;

use common::*;
use serde_json::{Value, json};
use timing::{Evidence, Record, Timing, Usage};

const USAGE: Usage = [100, 20, 5, 600, 200, 700];
const MODEL: &str = "gpt-6.1-sol";

fn fact(rows: &[Value], usage: Usage, restart: Option<usize>) -> Value {
    let mut state = Timing::default();
    let mut out = Evidence::default();
    for (i, row) in rows.iter().enumerate() {
        if restart == Some(i) {
            let encoded = serde_json::to_string(&state).unwrap();
            assert!(!encoded.contains("SECRET"));
            state = Timing::restore(&serde_json::from_str(&encoded).unwrap());
        }
        state.observe(row, MODEL, "turn-0", &mut out);
    }
    state.take_count("turn-0", MODEL).finish(
        rows.last().unwrap(),
        &Record {
            index: 0,
            timestamp: "2026-10-08T12:00:02.001000+00:00",
            task: "task",
            turn: "turn-0",
            model: MODEL,
            effort: "medium",
            version: "synthetic",
            usage,
        },
        &mut out,
    );
    assert_eq!(out.facts.len(), 1);
    out.facts.pop().unwrap()
}

#[test]
fn reasoning_is_part_of_output_at_each_serialized_boundary() {
    for (include_message, writes) in [(true, 5), (false, 5), (false, 3)] {
        let mut rows = response(0);
        let mut usage = USAGE;
        if writes != usage[2] {
            // The no-message parser example uses three cache writes, not five.
            usage[2] = writes;
            let counts = &mut rows[4]["payload"]["usage"];
            counts["cache_write_input_tokens"] = json!(writes);
            counts["ordinary_input_tokens"] = json!(usage[0] - usage[1] - writes);
            let counts = counts.clone();
            rows[5]["payload"]["info"] =
                json!({"last_token_usage":counts,"total_token_usage":counts});
        }
        if !include_message {
            rows.remove(3);
        }
        let full = fact(&rows, usage, None);
        assert_eq!(full["reason"], "");
        assert_eq!(full["usage"], json!(usage));
        let duration = full["end_ms"].as_f64().unwrap() - full["start_ms"].as_f64().unwrap();
        assert_eq!(full["usage"][3].as_f64().unwrap() * 1000. / duration, 300.);
        for split in 0..rows.len() {
            assert_eq!(fact(&rows, usage, Some(split)), full);
        }
    }
}

#[test]
fn trusted_record_one_token_drift_rejects_each_of_six_counters() {
    let rows = response(0);
    for (i, key) in timing::KEYS.iter().enumerate() {
        let mut trusted = USAGE;
        trusted[i] += 1;
        assert_eq!(
            fact(&rows, trusted, None)["reason"],
            "token_fields_mismatch",
            "{key}"
        );
    }
}

#[test]
fn missing_context_and_abort_cannot_certify_a_response() {
    let mut rows = response(0);
    assert_eq!(
        fact(&rows[1..], USAGE, None)["reason"],
        "incomplete_response_boundary"
    );
    rows.insert(
        4,
        json!({"type":"event_msg","payload":{"type":"turn_aborted"}}),
    );
    assert_eq!(
        fact(&rows, USAGE, None)["reason"],
        "incomplete_response_boundary"
    );
}

#[test]
fn pending_items_stop_at_128_without_checkpointing_content() {
    let mut rows = response(0);
    rows[1]["payload"]["item"]["text"] = json!("PRIVATE CONTENT");
    let mut state = Timing::default();
    let mut out = Evidence::default();
    for row in rows[..2].iter().chain(std::iter::repeat_n(&rows[1], 150)) {
        state.observe(row, MODEL, "turn-0", &mut out);
    }
    let saved = serde_json::to_value(state).unwrap();
    assert!(!saved.to_string().contains("PRIVATE"));
    assert_eq!(saved["items"].as_array().unwrap().len(), 128);
    assert_eq!(saved["reason"], "timing_state_limit");
    assert_eq!(
        serde_json::to_value(Timing::restore(&saved)).unwrap(),
        saved
    );
}

#[test]
fn malformed_output_metadata_is_unsafe_in_whole_and_streamed_messages() {
    for metadata in [
        json!(false),
        json!([]),
        json!("bad"),
        json!({"turn_id":123}),
        json!({"turn_id":[]}),
    ] {
        for size in [20, 10_000] {
            let mut rows = response(0);
            rows[3]["payload"]["content"] = json!("x".repeat(size));
            rows[3]["payload"]["internal_chat_message_metadata_passthrough"] = metadata.clone();
            assert_eq!(
                fact(&rows, USAGE, None)["reason"],
                "invalid_output_metadata"
            );
            let mut f = Fixture::new();
            append(&f.source("task"), &rows);
            f.capture();
            assert_eq!(
                f.scalar::<i64>("SELECT count(*) FROM ledger_speed_facts"),
                1
            );
            assert_eq!(
                f.reason(),
                "incomplete_response_boundary",
                "{metadata} size={size}"
            );
        }
    }
}
