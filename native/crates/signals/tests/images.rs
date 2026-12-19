mod common;
#[path = "images/preservation.rs"]
mod preservation;
use common::*;
use serde_json::{Value, json};
use std::{fs, path::PathBuf};

const TASK: &str = "07b936fd-4c91-4430-b953-677e7abaafe7";
const ART: &str = "exec-f1d4d3db-0e01-4588-8d00-f151f42a9ec3";

fn tool(id: &str, args: Value) -> Value {
    json!({"timestamp":"2026-09-12T10:00:02Z","type":"response_item","payload":{
        "type":"function_call","name":"image_gen","call_id":id,"arguments":args.to_string()}})
}
fn result(id: &str, output: Value) -> Value {
    json!({"timestamp":"2026-09-12T10:00:03Z","type":"response_item","payload":{
        "type":"function_call_output","call_id":id,"output":output}})
}
fn nested(id: &str, options: &str) -> Value {
    json!({"timestamp":"2026-09-12T10:00:02Z","type":"response_item","payload":{
        "type":"custom_tool_call","name":"exec","call_id":id,
        "input":format!("await tools.image_gen__imagegen({{prompt:'PRIVATE', {options}}});")}})
}
fn completion() -> Value {
    json!({"timestamp":"2026-09-12T10:00:04Z","type":"event_msg","payload":{"type":"item_completed",
        "item":{"type":"Extension","kind":"image_gen.generation","id":ART,"status":"completed","failure":null}}})
}
fn artifact(f: &Fixture, task: &str, signed: bool) -> PathBuf {
    let root = f.home.join("generated_images").join(task);
    fs::create_dir_all(&root).unwrap();
    let mut buf = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    buf.extend(1536u32.to_be_bytes());
    buf.extend(1024u32.to_be_bytes());
    if signed {
        buf.extend(b"c2pa.actions.v2 c2pa.signature ")
    }
    buf.extend(b"softwareAgent name gpt-image version 2.5 PRIVATE");
    let path = root.join(format!("{ART}.png"));
    fs::write(&path, buf).unwrap();
    path
}

#[test]
fn python_image_fixture_and_zero_usage_on_append() {
    let mut f = Fixture::new();
    let p = f.home.join("sessions/rollout-task-image.jsonl");
    append(
        &p,
        &[
            json!({"timestamp":"2026-09-12T10:00:00Z","type":"session_meta","payload":{"id":"task-image","cwd":"/repo/image"}}),
            json!({"timestamp":"2026-09-12T10:00:01Z","type":"turn_context","payload":{"turn_id":"turn-image","model":"gpt-5.6-terra"}}),
            tool(
                "call-1",
                json!({"model":"gpt-image-2","size":"1024x1024","quality":"high",
            "prompt":"SECRET","referenced_image_paths":["/private/input.png"]}),
            ),
        ],
    );
    f.capture();
    assert_eq!(
        f.scalar::<String>("SELECT outcome FROM ledger_image_events"),
        "attempted"
    );
    f.ensure_private();
    let id = f.scalar::<i64>("SELECT image_event_id FROM ledger_image_events");
    f.reopen();
    append(&p,&[result("call-1",json!({"model":"gpt-image-2","data":[{},{}],"usage":{
        "text_input_tokens":10,"cached_text_input_tokens":0,"image_input_tokens":0,"cached_image_input_tokens":0,
        "image_output_tokens":20,"total_tokens":30}}).to_string().into())]);
    f.capture();
    assert_eq!(
        id,
        f.scalar::<i64>("SELECT image_event_id FROM ledger_image_events")
    );
    // Exact text columns from test_support.image_call + image_result in Python.
    let evidence = r#"[{"confidence":"high","raw_identity":"gpt-image-2","source":"tool_invocation","version":""},{"confidence":"exact","raw_identity":"gpt-image-2","source":"response_usage","version":""}]"#;
    let usage = r#"{"cached_image_input_tokens":0,"cached_text_input_tokens":0,"image_input_tokens":0,"image_output_tokens":20,"text_input_tokens":10,"text_output_tokens":null,"total_tokens":30}"#;
    for table in ["image_operations", "ledger_image_events"] {
        assert_eq!(
            f.scalar::<String>(&format!("SELECT usage_json FROM {table}")),
            usage
        );
        assert_eq!(
            f.scalar::<String>(&format!("SELECT evidence_json FROM {table}")),
            evidence
        );
        assert_eq!(f.scalar::<i64>(&format!("SELECT count(*) FROM {table} WHERE kind='edit_reference'
            AND outcome='succeeded' AND output_count=2 AND output_width=1024 AND output_height=1024 AND quality='high'
            AND timestamp_us=1789207202000000 AND turn_id='turn-image' AND usage_role='root'")),1);
    }
    assert_eq!(
        f.scalar::<String>("SELECT model_family FROM ledger_image_events"),
        "gpt-image-2"
    );
    assert_eq!(
        f.scalar::<String>("SELECT project_key FROM image_operations"),
        "/repo/image"
    );
    assert_eq!(
        f.scalar::<i64>("SELECT count(*) FROM ledger_usage_events"),
        0
    );
    f.ensure_private();
}

#[test]
fn retry_direct_conflict_and_large_bounded_results() {
    let mut f = Fixture::new();
    let p = f.source("task");
    append(
        &p,
        &[
            tool("a", json!({"model":"gpt-image-2"})),
            result(
                "a",
                json!({"error":"failed","detail":"PRIVATE".repeat(200000)})
                    .to_string()
                    .into(),
            ),
            tool("b", json!({"model":"gpt-image-2"})),
            result(
                "b",
                json!({"model":"gpt-image-2.5-flare-2026-09-12","output_count":0,"n":2,"status":"succeeded"}),
            ),
            json!({"type":"response_item","timestamp":"2026-09-12T10:00:02Z","payload":{"type":"image_generation",
            "id":"direct","model":"gpt-image-2.9","data":[{},{},{}],"usage":{"image_tokens":{"input_tokens":11}}}}),
            tool(
                "d",
                json!({"prompt":"PRIVATE","input_image":"base64".repeat(200000)}),
            ),
            result(
                "d",
                json!({"data":[{"b64_json":"PRIVATE".repeat(200000)}]})
                    .to_string()
                    .into(),
            ),
        ],
    );
    f.capture();
    assert_eq!(
        f.scalar::<i64>("SELECT count(*) FROM ledger_image_events"),
        4
    );
    assert_eq!(
        f.scalar::<String>("SELECT outcome FROM ledger_image_events WHERE tool_call_id='a'"),
        "failed"
    );
    assert_eq!(f.scalar::<i64>("SELECT count(*) FROM ledger_image_events WHERE tool_call_id='b' AND model_variant='flare'
        AND output_count=0 AND json_array_length(evidence_json)=2"),1);
    assert_eq!(f.scalar::<i64>("SELECT count(*) FROM ledger_image_events WHERE tool_call_id='direct' AND model_family='unknown'
        AND output_count=3 AND json_extract(usage_json,'$.image_input_tokens')=11"),1);
    assert_eq!(
        f.scalar::<String>("SELECT outcome FROM ledger_image_events WHERE tool_call_id='d'"),
        "succeeded"
    );
    f.ensure_private();
}

#[test]
fn extension_artifact_recovery_preserves_language_rows() {
    let mut f = Fixture::new();
    let p = f.source(TASK);
    append(&p, &response(0));
    append(
        &p,
        &[
            nested(
                "fresh",
                "referenced_image_paths:null, num_last_images_to_include:null",
            ),
            completion(),
        ],
    );
    artifact(&f, TASK, true);
    f.capture();
    assert_eq!(f.images()["complete"], true);
    f.db.execute_batch(
        "DELETE FROM ledger_image_events; DELETE FROM image_operations;
        DELETE FROM ledger_meta WHERE key='image_backfill_state_v1'",
    )
    .unwrap();
    let rev = f.revision();
    let speed = f.speed();
    let id = f.scalar::<i64>("SELECT event_id FROM ledger_usage_events");
    assert_eq!(f.recover()["source_opens"], 0);
    assert_eq!(rev + 1, f.revision());
    assert_eq!(speed, f.speed());
    assert_eq!(
        f.scalar::<i64>("SELECT event_id FROM ledger_usage_events"),
        id
    );
    assert_eq!(f.scalar::<i64>("SELECT count(*) FROM ledger_image_events WHERE model_family='gpt-image-2.5' AND kind='generate'
        AND model_variant='unknown' AND output_count=1 AND output_width=1536 AND output_height=1024 AND output_format='png'"),1);
    f.recover();
    assert_eq!(f.revision(), rev + 1);
    f.ensure_private();
}

#[test]
fn nested_edits_unsigned_artifact_and_ambiguous_completion() {
    let mut f = Fixture::new();
    let p = f.source("task-nested");
    artifact(&f, "task-nested", false);
    append(
        &p,
        &[
            nested("ref", "referenced_image_paths:['/private/input.png']"),
            nested("prior", "num_last_images_to_include:1"),
            completion(),
            json!({"type":"response_item","payload":{"type":"custom_tool_call_output","call_id":"ref",
            "output":[{"text":format!("output_hint: {ART}.png {ART}.png")},{"text":"data:image/png;base64,PRIVATE"}]}}),
            json!({"type":"response_item","payload":{"type":"custom_tool_call","name":"exec","call_id":"false","input":"imagegen keyword only"}}),
        ],
    );
    f.capture();
    assert_eq!(
        f.scalar::<i64>("SELECT count(*) FROM ledger_image_events WHERE kind='edit_reference'"),
        2
    );
    assert_eq!(
        f.scalar::<String>("SELECT outcome FROM ledger_image_events WHERE tool_call_id='prior'"),
        "attempted"
    );
    assert_eq!(
        f.scalar::<i64>(
            "SELECT count(*) FROM ledger_image_events WHERE outcome='succeeded' AND output_count=1
        AND output_width=1536 AND model_family='unknown' AND evidence_json='[]'"
        ),
        1
    );
    f.ensure_private();
}

#[test]
fn replacement_clears_older_workset_before_artifact_recovery() {
    let mut f = Fixture::new();
    let p = f.source(TASK);
    append(&p, &[nested("fresh", ""), completion()]);
    f.capture();
    artifact(&f, TASK, true);
    f.db.execute_batch("UPDATE ledger_generations SET status='superseded';
        INSERT INTO ledger_generations(source_id,generation_key,generation_number,status,captured_size,
            captured_mtime_ns,head_sha256,boundary_sha256,record_count,captured_at)
        SELECT source_id,'next',2,'trusted',captured_size,captured_mtime_ns,head_sha256,boundary_sha256,
            record_count,captured_at FROM ledger_generations;
        UPDATE image_operations SET tool_call_id='old';
        INSERT INTO speed_cache_uncertain_tools VALUES ('07b936fd-4c91-4430-b953-677e7abaafe7','old')").unwrap();
    f.recover();
    assert_eq!(
        f.scalar::<i64>("SELECT count(*) FROM ledger_image_events"),
        2
    );
    assert_eq!(f.scalar::<i64>("SELECT count(*) FROM image_operations"), 1);
    assert_eq!(
        f.scalar::<String>("SELECT tool_call_id FROM image_operations"),
        "fresh"
    );
    assert_eq!(
        f.scalar::<i64>("SELECT count(*) FROM speed_cache_uncertain_tools WHERE turn_id='old'"),
        0
    );
}

#[test]
fn legacy_speed_replay_leaves_image_accounting_intact() {
    let mut f = Fixture::new();
    let p = f.source("mixed");
    append(&p, &response(0));
    append(
        &p,
        &[
            tool("a", json!({"prompt":"PRIVATE"})),
            result("a", json!({"data":[{}]})),
        ],
    );
    f.capture();
    f.db.execute_batch("DELETE FROM schema_meta WHERE key LIKE 'native-language-v1:%';
        DELETE FROM ledger_meta WHERE key LIKE 'native-signals%';
        DELETE FROM speed_recovery; DELETE FROM speed_cache_facts; DELETE FROM ledger_speed_identities; DELETE FROM ledger_speed_facts;
        CREATE TEMP TRIGGER forbid_update BEFORE UPDATE ON ledger_image_events BEGIN SELECT RAISE(ABORT,'unexpected image write'); END;").unwrap();
    let rev = f.revision();
    assert_eq!(f.recover()["sources"], 1);
    assert_eq!(f.revision(), rev);
    assert_eq!(
        f.scalar::<i64>("SELECT count(*) FROM ledger_image_events"),
        1
    );
    assert_eq!(
        f.scalar::<i64>("SELECT count(*) FROM ledger_speed_facts"),
        1
    );
}

#[test]
fn artifact_waits_for_trusted_publication() {
    let mut f = Fixture::new();
    let p = f.source(TASK);
    append(&p, &[nested("fresh", ""), completion()]);
    artifact(&f, TASK, true);
    f.recover();
    assert_eq!(f.images()["pending_tasks"], 1);
    assert_eq!(f.scalar::<i64>("SELECT count(*) FROM image_operations"), 0);
    f.capture();
    assert_eq!(f.images()["complete"], true);
    assert_eq!(
        f.scalar::<String>("SELECT outcome FROM ledger_image_events"),
        "succeeded"
    );
}

#[test]
fn unicode_long_call_and_checkout_attribution() {
    for escaped in [true, false] {
        let mut f = Fixture::new();
        // Publication now resolves the verified checkout in the same
        // transaction as the image. Supply the checkout before capture.
        let repo = f.home.join("project");
        fs::create_dir_all(repo.join(".git")).unwrap();
        fs::write(
            repo.join(".git/config"),
            "[remote \"origin\"]\nurl=https://example.com/a/b.git\n",
        )
        .unwrap();
        let p = f.home.join("sessions/rollout-unicode.jsonl");
        append(
            &p,
            &[
                json!({"type":"session_meta","timestamp":"2026-09-12T10:00:01Z",
            "payload":{"id":"unicode","cwd":repo,"cli_version":"synthetic"}}),
            ],
        );
        let mut row = tool(
            "long",
            json!({"prompt":format!("\u{4e2d}{}", "PRIVATE".repeat(1500)),
            "size":"1024x1536","quality":"high","output_format":"webp","referenced_image_paths":["/private/input.png"]}),
        );
        if escaped {
            row["payload"]["arguments"] = json!(
                row["payload"]["arguments"]
                    .as_str()
                    .unwrap()
                    .replace("\u{4e2d}", "\\u4e2d")
            );
        }
        append(&p, &[row]);
        f.language();
        assert_eq!(
            f.scalar::<String>("SELECT project_key FROM session_metadata"),
            "https://example.com/a/b"
        );
        assert_eq!(
            f.scalar::<String>("SELECT project_key FROM image_operations"),
            "https://example.com/a/b"
        );
        f.recover();
        assert_eq!(f.scalar::<i64>("SELECT count(*) FROM image_operations WHERE kind='edit_reference' AND output_width=1024
            AND output_height=1536 AND output_format='webp' AND quality='high' AND project_key='https://example.com/a/b'"),1);
        f.ensure_private();
    }
}

#[test]
fn explicit_partial_coverage_without_owner_or_valid_artifact() {
    let mut f = Fixture::new();
    let ambiguous = "11111111-1111-1111-1111-111111111111";
    let invalid = "22222222-2222-2222-2222-222222222222";
    artifact(&f, TASK, true);
    artifact(&f, ambiguous, true);
    fs::write(artifact(&f, invalid, false), b"not a PNG").unwrap();
    f.source(ambiguous);
    fs::write(
        f.home.join(format!("sessions/second-{ambiguous}.jsonl")),
        b"{}",
    )
    .unwrap();
    f.recover();
    assert_eq!(
        f.images(),
        json!({"status":"partial","complete":false,"tasks_total":3,"tasks_completed":0,
        "tasks_unavailable":3,"pending_tasks":0,"artifacts_total":3})
    );
    let value: Value =
        f.scalar("SELECT value FROM ledger_meta WHERE key='image_backfill_state_v1'");
    assert_eq!(value["unavailable"][TASK], "missing");
    assert_eq!(value["unavailable"][ambiguous], "ambiguous");
    assert_eq!(value["unavailable"][invalid], "invalid_artifact");
}
#[test]
fn removal_of_missing_artifact_owner_updates_coverage_without_new_usage() {
    let mut f = Fixture::new();
    let path = artifact(&f, TASK, true);
    f.recover();
    assert_eq!(f.images()["tasks_unavailable"], 1);
    let rev = f.revision();
    std::fs::remove_file(path).unwrap();
    f.recover();
    assert_eq!(f.images()["tasks_unavailable"], 0);
    assert_eq!(f.revision(), rev);
}
