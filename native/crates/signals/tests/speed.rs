mod common;
use common::*;
use serde_json::{Value, json};

// Output of the Python reference parser + speed_store.synchronize_speed on
// scripts/observed_speed_fixture.py:write_source(count=1).
const FACT: &str = r#"{"cli_version":"synthetic","effort":"medium","end_ms":1791460802000.0,"item_count":2,"metric_version":1,"min_item_ms":1000.0,"model":"gpt-6.1-sol","reason":"","record_index":0,"response_id":"response-0","start_ms":1791460800000.0,"task_id":"task","timestamp":"2026-10-08T12:00:02.001000+00:00","turn_id":"turn-0","usage":[100,20,5,600,200,700]}"#;

#[test]
fn python_observed_fixture_full_vs_all_append_boundaries() {
    for split in 0..=6 {
        let mut f = Fixture::new();
        let p = f.source("task");
        let rows = response(0);
        append(&p, &rows[..split]);
        f.capture();
        f.reopen();
        append(&p, &rows[split..]);
        f.language();
        let before = f.revision();
        f.recover();
        assert_eq!(f.revision(), before);
        assert_eq!(f.speed()["complete"], 1, "split={split}: {}", f.speed());
        assert_eq!(
            f.scalar::<String>("SELECT evidence_json FROM ledger_speed_facts"),
            FACT
        );
        assert_eq!(
            f.scalar::<String>("SELECT signature FROM ledger_speed_facts"),
            "0685362011eaa5447977c29ec0b148e9ef3d09bce11d16dbfac66e29fa40e2d5"
        );
        assert_eq!(
            f.scalar::<i64>("SELECT timestamp_us FROM ledger_speed_facts"),
            1791460802001000
        );
        let warm = f.speed();
        assert_eq!(
            f.capture(),
            json!({"changed":false,"source_opens":0,"source_bytes":0,"sources":0})
        );
        assert_eq!(warm, f.speed());
        f.ensure_private();
    }
}

#[test]
fn tools_revoke_only_overlapping_or_uncertain_turns_after_restart() {
    for (kind, why) in [
        ("ToolCall", "tool_execution_overlap"),
        ("FunctionCallOutput", "tool_execution_overlap"),
        ("Extension", "missing_tool_interval"),
        ("UnknownFutureItem", "missing_tool_interval"),
        ("Plan", ""),
    ] {
        let mut f = Fixture::new();
        let p = f.source("task");
        append(&p, &response(0));
        append(&p, &response(1));
        f.capture();
        f.reopen();
        let mut row = json!({"timestamp":"2026-10-09T12:00:00Z","type":"event_msg",
            "payload":{"type":"item_completed","turn_id":"turn-0","item":{"type":kind}}});
        if kind == "ToolCall" {
            row["payload"]["started_at_ms"] = json!(AT + 1);
            row["payload"]["completed_at_ms"] = json!(AT + 100);
        } else if kind == "FunctionCallOutput" {
            row = json!({"timestamp":"2026-10-08T12:00:01Z","type":"response_item","payload":{"type":"function_call_output","output":"PRIVATE"}})
        }
        append(&p, &[row]);
        let before = f.speed();
        f.capture();
        assert_eq!(f.reason(), why, "{kind}");
        assert_eq!(
            f.scalar::<String>("SELECT reason FROM ledger_speed_facts WHERE record_index=1"),
            ""
        );
        if !why.is_empty() {
            assert_ne!(f.speed(), before)
        }
        f.ensure_private();
    }
}

#[test]
fn superseding_non_winner_restores_surviving_response() {
    let mut f = Fixture::new();
    for id in ["a", "b"] {
        append(&f.source(id), &response(0));
    }
    let mut conflict = response(0);
    conflict[1]["payload"]["started_at_ms"] = json!(AT + 10);
    append(&f.source("c"), &conflict);
    f.capture();
    assert_eq!(
        f.scalar::<i64>("SELECT count(*) FROM ledger_speed_facts"),
        3
    );
    assert_eq!(
        f.scalar::<i64>("SELECT conflict FROM ledger_speed_identities"),
        1
    );
    f.db.execute_batch("UPDATE ledger_generations SET status='superseded' WHERE source_id=(SELECT source_id FROM ledger_sources WHERE source_key='c')").unwrap();
    assert_eq!(f.recover()["source_opens"], 0);
    assert_eq!(
        f.scalar::<i64>("SELECT conflict FROM ledger_speed_identities"),
        0
    );
    assert_eq!(f.speed()["complete"], 2);
}

#[test]
fn mismatch_and_usage_checks_do_not_mutate_language_rows() {
    for key in [
        "input_tokens",
        "cached_input_tokens",
        "cache_write_input_tokens",
        "output_tokens",
        "reasoning_output_tokens",
        "total_tokens",
    ] {
        let mut f = Fixture::new();
        let mut rows = response(0);
        rows[4]["payload"]["usage"][key] = json!(12345);
        append(&f.source("task"), &rows);
        f.capture();
        assert_eq!(f.reason(), "token_fields_mismatch", "{key}");
        assert_eq!(f.speed()["reasons"], json!({"no_usable_timing":1}));
    }
    let mut f = Fixture::new();
    append(&f.source("task"), &response(0));
    f.language();
    f.db.execute("UPDATE ledger_usage_events SET turn_id='different'", [])
        .unwrap();
    f.recover();
    assert_eq!(f.reason(), "trusted_event_mismatch");
    assert_eq!(
        f.scalar::<String>("SELECT turn_id FROM ledger_usage_events"),
        "different"
    );
}

#[test]
fn rolls_back_all_metadata_after_database_error() {
    let mut f = Fixture::new();
    append(&f.source("task"), &response(0));
    f.language();
    let rev = f.revision();
    f.db.execute_batch("CREATE TEMP TRIGGER reject BEFORE INSERT ON ledger_speed_facts BEGIN SELECT RAISE(ABORT,'synthetic'); END").unwrap();
    assert!(usage_signals::recover(&mut f.db, &f.home).is_err());
    assert_eq!(f.revision(), rev);
    assert_eq!(f.speed()["pending"], 1);
    assert_eq!(f.scalar::<i64>("SELECT count(*) FROM speed_cache_facts"), 0);
    assert_eq!(f.scalar::<i64>("SELECT count(*) FROM speed_recovery"), 0);
    f.db.execute_batch("DROP TRIGGER reject").unwrap();
    f.recover();
    assert_eq!(f.reason(), "");
}

#[test]
fn unusable_count_time_cannot_inherit_response_time() {
    let mut f = Fixture::new();
    let mut rows = response(0);
    rows[5]["timestamp"] = json!("2026-10-08T12:00:02.001000");
    append(&f.source("task"), &rows);
    f.capture();
    assert_eq!(f.reason(), "impossible_timestamp_order");
}

#[test]
fn failed_and_unsafe_boundaries() {
    type Mutation = fn(&mut Vec<Value>);
    let cases: &[(&str, Mutation)] = &[
        ("negative_item_duration", |v| {
            v[1]["payload"]["completed_at_ms"] = json!(AT - 1)
        }),
        ("sub_resolution_item_duration", |v| {
            v[1]["payload"]["completed_at_ms"] = json!(AT + 9)
        }),
        ("collapsed_item_duration", |v| {
            v[1]["payload"]["completed_at_ms"] = json!(AT)
        }),
        ("missing_reasoning_interval", |v| {
            v[1]["payload"]["item"]["type"] = json!("AgentMessage")
        }),
        ("overlapping_model_intervals", |v| {
            v[2]["payload"]["started_at_ms"] = json!(AT + 999)
        }),
        ("duplicate_item_identity", |v| {
            v[1]["payload"]["item"]["id"] = json!("answer-0")
        }),
        ("reversed_timestamp_order", |v| {
            v[5]["timestamp"] = v[0]["timestamp"].clone()
        }),
        ("ambiguous_response_records", |v| v.insert(5, v[4].clone())),
        ("turn_mismatch", |v| {
            v[4]["payload"]["turn_id"] = json!("other")
        }),
        ("model_mismatch", |v| {
            v[4]["payload"]["model"] = json!("other")
        }),
        ("missing_response_id", |v| {
            v[4]["payload"]["response_id"] = Value::Null
        }),
        ("incomplete_response_boundary", |v| {
            v.insert(
                4,
                json!({"type":"event_msg","payload":{"type":"turn_aborted"}}),
            )
        }),
    ];
    for (expected, mutate) in cases {
        let mut f = Fixture::new();
        let mut v = response(0);
        mutate(&mut v);
        append(&f.source("task"), &v);
        f.capture();
        assert_eq!(&f.reason(), expected);
    }
}
