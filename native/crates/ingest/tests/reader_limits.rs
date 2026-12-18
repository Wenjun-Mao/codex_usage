mod common;
use common::*;
use serde_json::{Value, json};
use std::{fs, io::Write, path::Path};
use usage_ingest::{CaptureLimits, capture_with_limits};

fn line(path: &Path, row: &str) {
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    writeln!(file, "{row}").unwrap();
}

// Do not build a recursive Value even in the fixture generator.
fn nested(depth: usize) -> String {
    format!("{}null{}", r#"{"a":["#.repeat(depth), "]}".repeat(depth))
}

fn clean(f: &Fixture) {
    let stats = f.capture();
    assert_eq!(stats["file_errors"], 0, "{stats}");
    assert_eq!(stats["pending_bytes"], 0, "{stats}");
    assert_eq!(stats["baseline_pending"], false, "{stats}");
}

#[test]
fn deep_fork_metadata_before_discriminator_is_not_stem_activity() {
    for depth in [65, 50_000] {
        let f = setup();
        let path = f.file("not-the-owner.jsonl");
        line(
            &path,
            &format!(
                r#"{{"payload":{{"extra":{},"id":"child","forked_fr\u006fm_id":"parent"}},"ty\u0070e":"session_meta"}}"#,
                nested(depth)
            ),
        );
        append(&path, &[token(100, 1), token(120, 2)]);
        clean(&f);
        assert_eq!(f.totals(), [20]);
        assert_eq!(f.scalar::<String>("select file_key from files"), "child");
        append(&path, &[token(140, 3)]);
        clean(&f);
        assert_eq!(f.totals(), [20, 20]);
    }
}

#[test]
fn deep_turn_changes_model_and_collaboration_after_restart() {
    let f = setup();
    let path = f.file("change.jsonl");
    append(
        &path,
        &[meta("change"), turn("a", "gpt-5.4", 1), token(100, 2)],
    );
    clean(&f);
    line(
        &path,
        &format!(
            r#"{{"type":"turn_context","payload":{{"extra":{},"turn_id":"b","collaboration_mode":{{"mode":"plan","settings":{{"model":"gpt-6.2-sol","reasoning_effort":"high"}}}}}}}}"#,
            nested(1000)
        ),
    );
    append(&path, &[token(120, 4)]);
    clean(&f);
    assert_eq!(f.totals(), [100, 20]);
    assert_eq!(f.scalar::<i64>(
        "select count(*) from usage_records where model='gpt-6.2-sol' and turn_id='b' and total_tokens=20"
    ), 1);
}

#[test]
fn malformed_is_noise_even_after_a_deep_value_or_a_projection_limit() {
    let f = setup();
    let path = f.file("noise.jsonl");
    append(&path, &[meta("noise"), turn("a", "original", 1)]);
    for key in ["extra", "source"] {
        line(
            &path,
            &format!(
                r#"{{"type":"turn_context","payload":{{"model":"bad","{key}":{},"invalid":[1,]}}}}"#,
                nested(150)
            ),
        );
    }
    line(
        &path,
        r#"{"type":"turn_context","payload":{"model":"bad","ignored":"\q"}}"#,
    );
    line(
        &path,
        r#"{"type":"turn_context","payload":{"model":"bad"}}trailing"#,
    );
    append(&path, &[token(20, 2)]);
    clean(&f);
    assert_eq!(
        f.scalar::<String>("select model from usage_records"),
        "original"
    );
}

#[test]
fn retained_depth_width_and_number_limits_never_guess_an_owner() {
    for source in [
        nested(50_000),
        format!(r#"{{"items":[{}0]}}"#, "0,".repeat(40_000)),
        r#"{"number":1e9999}"#.into(),
    ] {
        let f = setup();
        let path = f.file("guess.jsonl");
        line(
            &path,
            &format!(
                r#"{{"type":"session_meta","payload":{{"source":{source},"id":"real","forked_from_id":"parent"}}}}"#
            ),
        );
        append(&path, &[token(100, 1), token(120, 2)]);
        for _ in 0..2 {
            let stats = f.capture();
            assert_eq!(stats["file_errors"], 1, "{stats}");
            assert_eq!(stats["baseline_pending"], false);
            assert!(f.totals().is_empty());
            assert_eq!(
                f.scalar::<i64>("select count(*) from parser_checkpoints"),
                0
            );
            assert!(
                f.scalar::<String>("select error from files")
                    .contains("json_projection_limit")
            );
        }
    }
}

#[test]
fn unsupported_context_cannot_publish_suffix_with_previous_model() {
    let f = setup();
    let path = f.file("suffix.jsonl");
    append(&path, &[meta("suffix"), turn("a", "old", 1), token(100, 2)]);
    clean(&f);
    let end = path.metadata().unwrap().len();
    line(
        &path,
        &format!(
            r#"{{"type":"turn_context","payload":{{"collaboration_mode":{},"model":"new"}}}}"#,
            nested(1000)
        ),
    );
    append(&path, &[token(120, 4)]);
    let stats = f.capture();
    assert_eq!(stats["file_errors"], 1, "{stats}");
    assert_eq!(f.totals(), [100]);
    assert_eq!(
        f.scalar::<i64>("select byte_offset from parser_checkpoints"),
        end as i64
    );
    fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(end)
        .unwrap();
    append(&path, &[turn("b", "new", 3), token(120, 4)]);
    clean(&f);
    assert_eq!(f.totals(), [100, 20]);
    assert_eq!(
        f.scalar::<String>("select model from usage_records where total_tokens=20"),
        "new"
    );
}

fn padded(mut header: Value, size: usize) -> Value {
    header["payload"]["base_instructions"] = json!({"text":"x".repeat(size)});
    header
}

#[test]
fn large_header_regroups_mirrors_and_only_persists_presence() {
    let f = setup();
    let path = f.file("one.jsonl");
    append(&path, &[padded(meta("canonical"), 70_000), token(100, 1)]);
    let mirror = f.file("two.jsonl");
    fs::copy(&path, &mirror).unwrap();
    clean(&f);
    assert_eq!(f.totals(), [100]);
    assert_eq!(
        f.scalar::<String>("select file_key from files"),
        "canonical"
    );
    let state: String = f.scalar("select state_json from parser_checkpoints");
    assert!(state.len() < 4096);
    assert_eq!(
        serde_json::from_str::<Value>(&state).unwrap()["metadata"]["has_base_instructions"],
        true
    );
    assert_eq!(f.capture()["source_bytes_read"], 0);
    let data = fs::read_to_string(&mirror).unwrap();
    fs::write(&mirror, data.replace(":100", ":110")).unwrap();
    assert_eq!(f.capture()["file_errors"], 1);
    assert_eq!(f.totals(), [100]);
}

#[test]
fn large_page_header_recovers_gap_once_base_returns() {
    let f = setup();
    let base = f.rollout(THREAD);
    append(&base, &[header(None), token(100, 1)]);
    let page = f.rollout(PAGE);
    append(
        &page,
        &[
            padded(header(Some(boundary(THREAD, 2, &base))), 70_000),
            token(120, 3),
            token(150, 4),
        ],
    );
    fs::remove_file(&base).unwrap();
    clean(&f);
    assert_eq!(f.totals(), [30]);
    append(&base, &[header(None), token(100, 1)]);
    clean(&f);
    assert_eq!(f.totals(), [100, 20, 30]);
}

#[test]
fn header_budget_contention_rotates_instead_of_caching_partial_reads() {
    let f = setup();
    for (i, size) in [2 << 20, 7 << 20, 70_000].into_iter().enumerate() {
        let id = format!("session-{i}");
        append(
            &f.file(&format!("{i}.jsonl")),
            &[padded(meta(&id), size), token(100, 1)],
        );
    }
    for expected in [true, true, false] {
        let stats = f.capture();
        assert_eq!(stats["file_errors"], 0, "{stats}");
        assert!(stats["history_bytes"].as_u64().unwrap() <= 8 << 20);
        assert_eq!(stats["baseline_pending"], expected, "{stats}");
    }
    assert_eq!(f.totals(), [100, 100, 100]);
    assert_eq!(f.capture()["source_bytes_read"], 0);
}

#[test]
fn exact_header_ceiling_is_inclusive_and_exhaustion_is_local() {
    let f = setup();
    let path = f.file("a.jsonl");
    let empty = padded(meta("first"), 0).to_string().len() + 1;
    append(
        &path,
        &[padded(meta("first"), (8 << 20) - empty), token(20, 1)],
    );
    clean(&f);
    assert_eq!(f.totals(), [20]);

    let huge = f.file("b.jsonl");
    append(
        &huge,
        &[padded(meta("other"), (8 << 20) - empty + 1), token(40, 1)],
    );
    append(&f.file("c.jsonl"), &[meta("last"), token(60, 1)]);
    let stats = f.capture();
    assert_eq!(stats["history_bytes"], 8 << 20);
    assert_eq!(stats["file_errors"], 1);
    assert_eq!(stats["baseline_pending"], true);
    assert_eq!(f.totals(), [20]);
    let stats = f.capture();
    assert_eq!(stats["file_errors"], 1);
    assert_eq!(stats["baseline_pending"], false);
    assert_eq!(f.totals(), [20, 60]);
    fs::remove_file(&huge).unwrap();
    append(&huge, &[padded(meta("other"), 70_000), token(40, 1)]);
    clean(&f);
    assert_eq!(f.totals(), [20, 60, 40]);
}

#[test]
fn small_quantum_and_old_cached_refusal_do_not_poison_default_retry() {
    let f = setup();
    let path = f.file("small.jsonl");
    append(&path, &[padded(meta("real"), 70_000), token(100, 1)]);
    let limits = CaptureLimits {
        file_bytes: 4096,
        batch_bytes: 8192,
    };
    let stats = capture_with_limits(&mut f.open(), &f.home, false, limits, &[]).unwrap();
    assert_eq!(stats["file_errors"], 1);
    assert_eq!(stats["baseline_pending"], false);
    assert!(f.totals().is_empty());
    let changed = f
        .open()
        .execute(
            "update schema_meta set key=replace(key,'-v2:', '-v1:'),
        value=json_set(value,'$[1]',json_object('Err','paginated_history_header_budget_exhausted'))
        where key glob 'native-header-v2:*'",
            [],
        )
        .unwrap();
    assert_eq!(changed, 1);
    clean(&f);
    assert_eq!(f.totals(), [100]);
}

#[test]
fn timestamp_between_discriminators_still_drains_across_quanta() {
    let f = setup();
    let path = f.file("drain.jsonl");
    append(&path, &[meta("drain")]);
    line(
        &path,
        &format!(
            r#"{{"type":"response_item","timestamp":"{TIME}","ordinal":1,"payload":{{"type":"message","content":"{}"}}}}"#,
            "x".repeat(8000)
        ),
    );
    append(&path, &[token(100, 2)]);
    let limits = CaptureLimits {
        file_bytes: 4096,
        batch_bytes: 4096,
    };
    for _ in 0..3 {
        let stats = capture_with_limits(&mut f.open(), &f.home, false, limits, &[]).unwrap();
        assert_eq!(stats["file_errors"], 0, "{stats}");
        assert!(stats["parse_bytes"].as_u64().unwrap() <= limits.batch_bytes);
    }
    assert_eq!(f.totals(), [100]);
    assert_eq!(f.capture()["source_bytes_read"], 0);
}

#[test]
fn checkpoint_stops_before_short_incomplete_tool_and_image_rows() {
    for (envelope, kind) in [
        ("response_item", "function_call_output"),
        ("response_item", "custom_tool_call_output"),
        ("response_item", "image_generation_call"),
        ("event_msg", "item_completed"),
    ] {
        let f = setup();
        let path = f.file("partial.jsonl");
        append(&path, &[meta("partial")]);
        let boundary = path.metadata().unwrap().len();
        let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        write!(file,
            r#"{{"type":"{envelope}","timestamp":"{TIME}","payload":{{"type":"{kind}","call_id":"unfinish"#
        ).unwrap();
        let stats = f.capture();
        assert_eq!(stats["file_errors"], 0, "{stats}");
        assert_eq!(stats["baseline_pending"], false);
        assert_eq!(
            f.scalar::<i64>("select byte_offset from parser_checkpoints"),
            boundary as i64
        );
        writeln!(file, r#"ed"}}}}"#).unwrap();
        append(&path, &[token(100, 1)]);
        clean(&f);
        assert_eq!(f.totals(), [100]);
    }
}
