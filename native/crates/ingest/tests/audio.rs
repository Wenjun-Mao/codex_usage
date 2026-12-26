mod common;
#[path = "audio/foreign.rs"]
mod foreign;
#[path = "audio/idle.rs"]
mod idle;
use common::*;
use serde_json::{Value, json};

const CLIP: &str = "Task ID: example-sound-receipt";
const EVENTS: &str = "SELECT count(*) FROM ledger_audio_events e JOIN ledger_generations g USING(generation_id) WHERE g.status='trusted'";

fn sound(call: &str) -> Value {
    json!({"type":"event_msg","timestamp":"2026-12-24T20:54:26.251Z","payload":{
        "type":"item_completed","thread_id":THREAD,"turn_id":"turn",
        "started_at_ms":1798145658575_i64,"completed_at_ms":1798145666251_i64,
        "item":{"type":"McpToolCall","server":"codex_apps","connectorId":"connector_openai_audiogen",
            "id":call,"status":"completed","tool":"sound.generate_audio",
            "arguments":{"seconds":2.4,"prompt":"secret text"},
            "result":{"isError":false,"content":[{"type":"text","text":CLIP},
                {"type":"resource_link","uri":"https://invalid/?secret-key","mimeType":"audio/wav","size":460844},
                {"type":"resource_link","mimeType":"application/octet-stream","size":49}]}
        }
    }})
}

fn start(f: &Fixture) -> std::path::PathBuf {
    let path = f.rollout(THREAD);
    append(
        &path,
        &[
            meta(THREAD),
            turn("turn", "gpt-6.3-astra", 1),
            token(100, 2),
        ],
    );
    path
}

fn legacy(f: &Fixture) {
    // Pin the upgrade window independently of the CI host's wall clock.
    let at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_798_145_667);
    std::fs::OpenOptions::new()
        .write(true)
        .open(f.rollout(THREAD))
        .unwrap()
        .set_modified(at)
        .unwrap();
    f.capture();
    f.open()
        .execute_batch(
            "DROP TABLE ledger_audio_events;
        DELETE FROM ledger_meta WHERE key='audio_coverage_v1';
        DELETE FROM schema_meta WHERE key='native-sound-recovery-v1';",
        )
        .unwrap();
}

#[test]
fn capture_projects_one_opaque_receipt_not_media_or_language() {
    let f = setup();
    let path = start(&f);
    append(&path, &[sound("secret-call"), sound("secret-call")]);
    f.capture();
    assert_eq!(f.scalar::<i64>(EVENTS), 1);
    assert_eq!(
        f.scalar::<i64>(
            "SELECT count(*) FROM ledger_audio_events e
         JOIN ledger_contexts c USING(project_id) WHERE requested_ms=2400 AND elapsed_ms=7676
         AND wav_bytes=460844 AND timestamp_us=1798145666251000 AND kind='generate'
         AND allow_estimate=1 AND outcome='succeeded'"
        ),
        1
    );
    let text: String =
        f.scalar("SELECT call_hash||owner_hash||receipt_hash FROM ledger_audio_events");
    assert_eq!(text.len(), 192);
    assert!(text.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_eq!(f.totals(), [100]);
    let rev = f.revision();
    assert_eq!(f.capture()["source_bytes_read"], 0);
    assert_eq!(f.revision(), rev);
    let state: String = f.scalar("SELECT state_json FROM parser_checkpoints");
    for forbidden in [
        "secret",
        "example-sound-receipt",
        "460844",
        "voice_id",
        "source_state",
    ] {
        assert!(!state.contains(forbidden));
    }
}

#[test]
fn exact_tool_owner_turn_and_request_boundaries() {
    let f = setup();
    let path = start(&f);
    for (i, (field, value)) in [
        ("/payload/item/connectorId", "unrelated"),
        ("/payload/item/tool", "sound.get_history"),
        ("/payload/item/type", "function_call"),
        ("/payload/item/server", "another"),
        ("/payload/type", "item_started"),
        ("/payload/thread_id", PAGE),
        ("/payload/turn_id", "other"),
        ("/type", "response_item"),
    ]
    .into_iter()
    .enumerate()
    {
        let mut row = sound(&format!("call-{i}"));
        *row.pointer_mut(field).unwrap() = json!(value);
        append(&path, &[row]);
    }
    append(
        &path,
        &[json!({"type":"event_msg","payload":{"type":"task_complete","turn_id":"turn"}})],
    );
    f.capture();
    append(&path, &[sound("closed")]);
    f.capture();
    assert_eq!(f.scalar::<i64>(EVENTS), 0);
    legacy(&f);
    f.capture();
    assert_eq!(f.scalar::<i64>(EVENTS), 0);
    assert_eq!(
        f.scalar::<String>("SELECT value FROM ledger_meta WHERE key='audio_coverage_v1'"),
        r#"{"status":"partial"}"#
    );
    assert_eq!(f.totals(), [100]);
}

#[test]
fn different_evidence_for_one_call_fails_closed_and_rotation_copies_once() {
    let f = setup();
    let path = start(&f);
    append(&path, &[sound("a")]);
    f.capture();
    replace(&path, &[sound("a"), token(120, 4)]);
    f.capture();
    assert_eq!(f.totals(), [100, 20]);
    assert_eq!(f.scalar::<i64>(EVENTS), 1);
    let mut other = sound("a");
    other["payload"]["item"]["arguments"]["seconds"] = json!(7);
    append(&path, &[other, sound("a")]);
    f.capture();
    assert_eq!(f.scalar::<i64>(EVENTS), 1);
    assert_eq!(
        f.scalar::<i64>(&format!(
            "{EVENTS} AND outcome='unverified' AND allow_estimate=0"
        )),
        1
    );
}

#[test]
fn estimates_are_not_inferred_from_errors_lookups_or_explicit_metering() {
    let f = setup();
    let path = start(&f);
    let mut failed = sound("failed");
    failed["payload"]["item"]["result"]["isError"] = json!(true);
    let mut pending = sound("submitted");
    pending["payload"]["item"]["result"]["content"] = json!([{"type":"text","text":CLIP}]);
    let mut lookup = sound("lookup");
    let item = &mut lookup["payload"]["item"];
    item["tool"] = json!("sound.get_audio_result");
    item["arguments"] = json!({"task_id":"example-sound-receipt"});
    let mut unrelated = lookup.clone();
    unrelated["payload"]["item"]["id"] = json!("unrelated");
    unrelated["payload"]["item"]["arguments"]["task_id"] = json!("other-receipt");
    let mut metered = sound("metered");
    metered["payload"]["item"]["result"]["usage"] = json!({"audio_tokens":0});
    let mut partial = sound("partial");
    partial["payload"]["item"]["result"]["content"][1]["_meta"] = json!({"credits":0});
    let mut missing = sound("missing");
    missing["payload"]["item"]["arguments"] = json!({});
    let mut extension = sound("extension");
    extension["payload"]["item"]["tool"] = json!("sound.extend_audio");
    extension["payload"]["item"]["arguments"] = json!({"seconds":1.2,"source_state":"sensitive"});
    append(
        &path,
        &[
            failed, pending, lookup, unrelated, metered, partial, missing, extension,
        ],
    );
    f.capture();
    assert_eq!(f.scalar::<i64>(EVENTS), 7);
    for (condition, expected) in [
        ("outcome='failed' AND allow_estimate=0", 1),
        ("outcome='attempted' AND wav_bytes IS NULL", 1),
        ("kind='lookup' AND requested_ms IS NULL", 1),
        (
            "kind='generate' AND outcome='succeeded' AND allow_estimate=0",
            3,
        ),
        (
            "kind='extend' AND requested_ms=1200 AND allow_estimate=1",
            1,
        ),
    ] {
        assert_eq!(
            f.scalar::<i64>(&format!("{EVENTS} AND {condition}")),
            expected,
            "{condition}"
        );
    }
}

#[test]
fn legacy_upgrade_recovers_matching_turn_exactly_once() {
    let f = setup();
    let path = start(&f);
    append(&path, &[sound("one")]);
    legacy(&f);
    let rev = f.revision();
    f.capture();
    assert_eq!(f.scalar::<i64>(EVENTS), 1);
    assert_eq!(f.revision(), rev + 1);
    let rev = f.revision();
    assert_eq!(f.capture()["source_bytes_read"], 0);
    assert_eq!(f.revision(), rev);
    assert_eq!(f.totals(), [100]);
}

#[test]
fn legacy_recovery_never_guesses_a_project_from_an_unmatched_turn() {
    let f = setup();
    let path = start(&f);
    let mut row = sound("other");
    row["payload"]["turn_id"] = json!("unmatched");
    append(&path, &[row]);
    legacy(&f);
    f.capture();
    assert_eq!(f.scalar::<i64>(EVENTS), 0);
    assert_eq!(
        f.scalar::<String>("SELECT value FROM ledger_meta WHERE key='audio_coverage_v1'"),
        r#"{"status":"partial"}"#
    );
    assert_eq!(f.totals(), [100]);
}

#[test]
fn interrupted_upgrade_recovers_both_slices_without_recounting() {
    let f = setup();
    let path = start(&f);
    append(
        &path,
        &[
            sound("older"),
            json!({"type":"response_item","payload":{
        "type":"function_call_output","output":"x".repeat(2<<20)}}),
            sound("crossing"),
            turn("turn", "gpt-6.3-astra", 3),
            sound("recent"),
        ],
    );
    legacy(&f);
    let limited = || {
        let budget = usage_ingest::CaptureLimits {
            batch_bytes: 2 << 20,
            file_bytes: 2 << 20,
        };
        let stats =
            usage_ingest::capture_with_limits(&mut f.open(), &f.home, false, budget, &[]).unwrap();
        assert!(stats["parse_bytes"].as_u64().unwrap() <= budget.batch_bytes);
    };
    limited();
    assert_eq!(f.scalar::<i64>(EVENTS), 1);
    f.open()
        .execute(
            "DELETE FROM schema_meta WHERE key='native-sound-recovery-v1'",
            [],
        )
        .unwrap();
    limited();
    assert_eq!(f.scalar::<i64>(EVENTS), 1);
    limited();
    assert_eq!(f.scalar::<i64>(EVENTS), 3);
    assert_eq!(f.capture()["source_bytes_read"], 0);
    assert_eq!(f.totals(), [100]);
}

#[test]
fn older_writer_advancing_language_alone_reopens_covered_generation() {
    let f = setup();
    let path = start(&f);
    let set_time = || {
        std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_798_145_667))
            .unwrap()
    };
    set_time();
    f.capture();
    let covered: String =
        f.scalar("SELECT value FROM schema_meta WHERE key='native-sound-covered-v1'");
    append(&path, &[sound("later"), token(150, 4)]);
    set_time();
    f.capture();
    assert_eq!(f.scalar::<i64>(EVENTS), 1);
    // Restore the Sound state left behind by a v3.1.2 capture.
    f.open()
        .execute("DELETE FROM ledger_audio_events", [])
        .unwrap();
    f.open()
        .execute(
            "UPDATE schema_meta SET value=? WHERE key='native-sound-covered-v1'",
            [covered],
        )
        .unwrap();
    f.capture();
    assert_eq!(f.scalar::<i64>(EVENTS), 1);
    assert_eq!(f.totals(), [100, 50]);
    let revision = f.revision();
    assert_eq!(f.capture()["source_bytes_read"], 0);
    assert_eq!(f.scalar::<i64>(EVENTS), 1);
    assert_eq!(f.revision(), revision);
}

#[test]
fn audio_only_source_does_not_expose_the_session_id_as_a_project() {
    let f = setup();
    append(
        &f.rollout(THREAD),
        &[
            json!({"type":"session_meta","timestamp":TIME,"payload":{"id":THREAD}}),
            turn("turn", "gpt-6.3-astra", 1),
            sound("only"),
        ],
    );
    f.capture();
    assert_eq!(f.scalar::<i64>(EVENTS), 1);
    assert_eq!(
        f.scalar::<String>(
            "SELECT label FROM ledger_audio_events JOIN ledger_projects USING(project_id)"
        ),
        "Unassigned"
    );
    assert!(f.totals().is_empty());
}
