use super::*;
use std::cell::Cell;
use std::io::Write;
use usage_ingest::{CaptureLimits, audio_pending, capture_with_limits, resume_audio};

const MIB: u64 = 1 << 20;
const CURSOR: &str = "SELECT value FROM schema_meta WHERE key='native-sound-recovery-v1'";

fn padding() -> Value {
    json!({"type":"response_item","timestamp":TIME,"payload":{
        "type":"function_call_output","output":"x".repeat(2 << 20)}})
}

fn upgrade(f: &Fixture) {
    legacy(f);
    let budget = CaptureLimits {
        batch_bytes: 2 * MIB,
        file_bytes: 2 * MIB,
    };
    capture_with_limits(&mut f.open(), &f.home, false, budget, &[]).unwrap();
    assert!(audio_pending(&f.open()).unwrap());
}

fn pending() -> Fixture {
    let f = setup();
    append(&start(&f), &[sound("older"), padding(), padding()]);
    upgrade(&f);
    f
}

fn idle(f: &Fixture, budget: u64) -> bool {
    resume_audio(&mut f.open(), &f.home, budget, &|| false).unwrap()
}

#[test]
fn negative_scan_persists_a_legacy_cursor_without_advancing_language_or_revision() {
    let f = pending();
    let revision = f.revision();
    let before: String = f.scalar(CURSOR);
    assert_eq!(f.scalar::<i64>(EVENTS), 0);
    assert!(idle(&f, 2 * MIB));
    let after: String = f.scalar(CURSOR);
    assert_ne!(after, before);
    let offset = |s: &str| {
        serde_json::from_str::<Value>(s).unwrap()["pending"][0][1]
            .as_u64()
            .unwrap()
    };
    assert!((1..=2 * MIB).contains(&(offset(&before) - offset(&after))));
    assert_eq!(f.revision(), revision);
    assert!(!idle(&f, 8 * MIB));
    assert!(!audio_pending(&f.open()).unwrap());
    assert_eq!(f.scalar::<i64>(EVENTS), 1);
    assert_eq!(f.revision(), revision + 1);
    assert!(!idle(&f, 8 * MIB));
    assert_eq!(f.capture()["source_bytes_read"], 0);
    assert_eq!(f.totals(), [100]);
    assert_eq!(f.revision(), revision + 1);
}

#[test]
fn short_budget_and_foreground_preemption_leave_no_uncommitted_evidence() {
    let f = pending();
    let original: String = f.scalar(CURSOR);
    let revision = f.revision();
    assert!(!idle(&f, MIB + 1));
    let calls = Cell::new(0);
    // Last pre-commit check, after the receipt has been staged in the transaction.
    assert!(
        !resume_audio(&mut f.open(), &f.home, 8 * MIB, &|| {
            calls.set(calls.get() + 1);
            calls.get() >= 5
        })
        .unwrap()
    );
    assert!(calls.get() >= 5);
    assert_eq!(f.scalar::<String>(CURSOR), original);
    assert_eq!(f.revision(), revision);
    assert_eq!(f.scalar::<i64>(EVENTS), 0);
    assert!(!idle(&f, 8 * MIB));
    assert_eq!(f.scalar::<i64>(EVENTS), 1);
}

#[test]
fn pending_opener_survives_multiple_blocks_and_reopened_connections() {
    let f = setup();
    let path = start(&f);
    append(&path, &[padding(), padding(), padding(), sound("late")]);
    upgrade(&f);
    let waiting: String = f.scalar(CURSOR);
    assert!(!waiting.contains("secret"));
    assert!(!waiting.contains("example-sound-receipt"));
    assert_eq!(f.scalar::<i64>(EVENTS), 0);
    for _ in 0..8 {
        if !idle(&f, 2 * MIB) {
            break;
        }
        assert_eq!(f.scalar::<i64>(EVENTS), 0);
    }
    assert_eq!(f.scalar::<i64>(EVENTS), 1);
    assert!(!audio_pending(&f.open()).unwrap());
    assert_eq!(f.totals(), [100]);
}

#[test]
fn out_of_order_timestamps_and_escaped_connectors_do_not_hide_a_call() {
    let f = setup();
    let path = start(&f);
    let row = sound("escaped")
        .to_string()
        .replace("connector_openai", r"c\u006fnnector_openai");
    writeln!(
        std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap(),
        "{row}"
    )
    .unwrap();
    append(&path, &[padding(), padding(), token(125, 3)]);
    upgrade(&f);
    assert!(!idle(&f, 8 * MIB));
    assert_eq!(f.scalar::<i64>(EVENTS), 1);
    assert_eq!(f.totals(), [100, 25]);
}

#[test]
fn idle_cannot_trust_replaced_inputs_or_borrow_a_different_home() {
    let f = pending();
    let another = setup();
    let original: String = f.scalar(CURSOR);
    assert!(!resume_audio(&mut f.open(), &another.home, 8 * MIB, &|| false).unwrap());
    replace(&f.rollout(THREAD), &[token(150, 4)]);
    assert!(!idle(&f, 8 * MIB));
    assert_eq!(f.scalar::<String>(CURSOR), original);
    assert_eq!(f.scalar::<i64>(EVENTS), 0);
    assert_eq!(f.totals(), [100]);
}

#[test]
fn only_foreground_verified_rotation_can_carry_pending_history_forward() {
    let f = pending();
    let path = f.rollout(THREAD);
    let before: i64 =
        f.scalar("SELECT generation_id FROM ledger_generations WHERE status='trusted'");
    replace(&path, &[sound("new"), token(160, 5)]);
    std::fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_798_145_680))
        .unwrap();
    assert!(!idle(&f, 8 * MIB));
    f.capture();
    let after: i64 =
        f.scalar("SELECT generation_id FROM ledger_generations WHERE status='trusted'");
    assert_ne!(before, after);
    assert_eq!(f.scalar::<i64>(EVENTS), 1);
    assert!(!idle(&f, 8 * MIB));
    assert_eq!(f.scalar::<i64>(EVENTS), 2);
    assert!(!audio_pending(&f.open()).unwrap());
    f.capture();
    assert_eq!(f.totals(), [100, 60]);
    assert_eq!(f.scalar::<i64>(EVENTS), 2);
}

#[test]
fn changed_head_in_a_growing_source_does_not_block_another_cursor() {
    let f = setup();
    append(&start(&f), &[sound("first"), padding(), padding()]);
    let other = f.file(&format!("rollout-2026-10-13T01-00-00-{PAGE}.jsonl"));
    let mut row = sound("second");
    row["payload"]["thread_id"] = json!(PAGE);
    append(
        &other,
        &[
            meta(PAGE),
            turn("turn", "gpt-6.3-astra", 1),
            token(80, 2),
            row,
            padding(),
            padding(),
        ],
    );
    std::fs::OpenOptions::new()
        .write(true)
        .open(&other)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_798_145_670))
        .unwrap();
    upgrade(&f);
    assert_eq!(f.scalar::<i64>(EVENTS), 0);
    let cursor: Value = serde_json::from_str(&f.scalar::<String>(CURSOR)).unwrap();
    assert_eq!(cursor["pending"].as_array().unwrap().len(), 2);
    let id = cursor["pending"][0][0].as_i64().unwrap();
    let path: String = f.scalar(&format!(
        "SELECT path FROM ledger_sources JOIN ledger_generations
         USING(source_id) WHERE generation_id={id}"
    ));
    std::fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .write_all(b"!")
        .unwrap();
    append(std::path::Path::new(&path), &[token(200, 7)]);
    assert!(idle(&f, 8 * MIB));
    assert_eq!(f.scalar::<i64>(EVENTS), 1);
    assert_ne!(
        f.scalar::<i64>("SELECT generation_id FROM ledger_audio_events"),
        id
    );
    assert!(!idle(&f, 8 * MIB));
    let after: Value = serde_json::from_str(&f.scalar::<String>(CURSOR)).unwrap();
    assert_eq!(after["pending"], json!([cursor["pending"][0]]));
}

#[test]
fn damaged_cursor_and_mismatched_language_proof_require_foreground_recovery() {
    let f = pending();
    let original: String = f.scalar(CURSOR);
    f.open()
        .execute(
            "UPDATE schema_meta SET value='bad' WHERE key='native-sound-recovery-v1'",
            [],
        )
        .unwrap();
    assert!(!idle(&f, 8 * MIB));
    f.open()
        .execute(
            "UPDATE schema_meta SET value=? WHERE key='native-sound-recovery-v1'",
            [original.as_str()],
        )
        .unwrap();
    f.open()
        .execute(
            "UPDATE parser_checkpoints SET state_json=state_json||' '",
            [],
        )
        .unwrap();
    assert!(!idle(&f, 8 * MIB));
    assert_eq!(f.scalar::<String>(CURSOR), original);
    assert_eq!(f.scalar::<i64>(EVENTS), 0);
}

#[test]
fn neither_half_of_a_split_turn_boundary_grants_authority() {
    for marker_last in [false, true] {
        let f = setup();
        let close = if marker_last {
            json!({"type":"event_msg","payload":{"text":"x".repeat(2 << 20),"type":"task_complete"}})
        } else {
            json!({"type":"event_msg","payload":{"type":"task_complete","text":"x".repeat(2 << 20)}})
        };
        append(&start(&f), &[close, sound("closed")]);
        upgrade(&f);
        assert!(!idle(&f, 8 * MIB));
        assert_eq!(f.scalar::<i64>(EVENTS), 0);
        assert_eq!(
            f.scalar::<String>("SELECT value FROM ledger_meta WHERE key='audio_coverage_v1'"),
            r#"{"status":"partial"}"#
        );
    }
}

#[test]
fn legacy_pending_replays_only_if_fragment_proof_was_missing() {
    let f = setup();
    append(&start(&f), &[padding(), padding(), sound("pending")]);
    upgrade(&f);
    let mut queue: Value = serde_json::from_str(&f.scalar::<String>(CURSOR)).unwrap();
    let wait = queue["waiting"]
        .as_object_mut()
        .unwrap()
        .values_mut()
        .next()
        .unwrap();
    assert_eq!(
        wait[0].as_object_mut().unwrap().remove("fragments_checked"),
        Some(json!(true))
    );
    let last = queue["pending"][0][1].as_u64().unwrap();
    f.open()
        .execute(
            "UPDATE schema_meta SET value=? WHERE key='native-sound-recovery-v1'",
            [queue.to_string()],
        )
        .unwrap();
    assert!(idle(&f, 2 * MIB));
    let new: Value = serde_json::from_str(&f.scalar::<String>(CURSOR)).unwrap();
    assert!(new["pending"][0][1].as_u64().unwrap() > last);
    assert!(!idle(&f, 8 * MIB));
    assert_eq!(f.scalar::<i64>(EVENTS), 1);
    assert_eq!(f.totals(), [100]);
}

#[test]
fn deferred_turn_cannot_publish_under_an_obsolete_project() {
    let f = setup();
    append(&start(&f), &[padding(), padding(), sound("deferred")]);
    upgrade(&f);
    let queue: Value = serde_json::from_str(&f.scalar::<String>(CURSOR)).unwrap();
    assert_eq!(queue["waiting"].as_object().unwrap().len(), 1);
    f.open()
        .execute_batch(
            "INSERT INTO ledger_projects(project_key,label,aliases_json,repository_url)
        VALUES('replacement','Replacement','[]','');
        UPDATE ledger_contexts SET project_id=(SELECT project_id FROM ledger_projects
        WHERE project_key='replacement')",
        )
        .unwrap();
    assert!(!idle(&f, 8 * MIB));
    assert_eq!(f.scalar::<i64>(EVENTS), 0);
    assert_eq!(
        f.scalar::<String>("SELECT value FROM ledger_meta WHERE key='audio_coverage_v1'"),
        r#"{"status":"partial"}"#
    );
    assert_eq!(f.totals(), [100]);
}
