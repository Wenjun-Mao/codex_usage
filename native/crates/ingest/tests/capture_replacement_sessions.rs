mod common;
use common::*;
use serde_json::{Value, json};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
};

fn clean(f: &Fixture) -> Value {
    let stats = f.capture();
    assert_eq!(stats["file_errors"], 0, "{stats}");
    stats
}

fn sample() -> Value {
    let mut row = token(100, 1);
    row["payload"]["info"]["total_token_usage"] = json!({
        "input_tokens":80,"cached_input_tokens":20,"output_tokens":20,"total_tokens":100
    });
    row
}

#[test]
fn structured_ownership_precedence_and_guardian_fallback() {
    let f = setup();
    let guardian = json!({"subagent":{"other":"guardian"}});
    let review = json!({"subagent":{"other":"review"}});
    let cases = [
        (
            "spawn",
            json!({"subagent":{"thread_spawn":{"parent_thread_id":"parent"}}}),
            "top-level",
            "",
            "parent",
        ),
        (
            "guardian",
            guardian.clone(),
            "immediate-parent",
            "root",
            "immediate-parent",
        ),
        ("fallback", guardian.clone(), "", "root", "root"),
        ("explicit", review.clone(), "parent", "", "parent"),
        ("self", guardian, "", "self", ""),
        ("review", review, "", "root", ""),
    ];
    for (id, source, immediate, owner, _) in &cases {
        let mut row = meta(id);
        row["payload"]["source"] = source.clone();
        if !immediate.is_empty() {
            row["payload"]["parent_thread_id"] = json!(immediate);
        }
        if !owner.is_empty() {
            row["payload"]["session_id"] = json!(owner);
        }
        append(&f.file(&format!("{id}.jsonl")), &[row, sample()]);
    }
    clean(&f);
    let db = f.open();
    for (id, _, _, _, expected) in cases {
        let (parent, role): (String, String) = db
            .query_row(
                "select parent_task_id, usage_role from ledger_usage_events where task_id=?",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(parent, expected, "{id}");
        assert_eq!(role, "subagent", "{id}");
    }
}

#[test]
fn malformed_markers_stay_root_and_parentless_reviews_keep_usage() {
    let f = setup();
    let cases = [
        ("root", json!("cli"), "root"),
        ("malformed", json!({"subagent":"review"}), "root"),
        ("review", json!({"subagent":{"other":"review"}}), "subagent"),
    ];
    for (id, source, _) in &cases {
        let mut row = meta(id);
        row["payload"]["source"] = source.clone();
        append(
            &f.file(&format!("{id}.jsonl")),
            &[row, turn("t", "gpt-5.6-sol", 1), sample()],
        );
    }
    assert_eq!(clean(&f)["files_parsed"], 3);
    for pass in 0..2 {
        if pass == 1 {
            assert_eq!(clean(&f)["files_reused"], 3);
        }
        let db = f.open();
        assert_eq!(f.totals(), [100, 100, 100]);
        for (id, _, role) in &cases {
            let (actual,parent,sub):(String,String,bool) = db.query_row(
                "select e.usage_role, e.parent_task_id, json_extract(p.state_json,'$.root_metadata.is_subagent')
                 from ledger_usage_events e join ledger_generations using(generation_id)
                 join ledger_sources using(source_id) join parser_checkpoints p on p.file_key=source_key
                 where task_id=? and status='trusted'",[id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
            assert_eq!(actual, *role, "{id}");
            assert!(parent.is_empty());
            assert_eq!(sub, *role == "subagent");
        }
    }
}

#[test]
fn unicode_discriminators_keep_turn_and_collaboration_mode() {
    let f = setup();
    let rows = [
        (
            meta("escaped-session"),
            "session_meta",
            r"\u0073ession_meta",
        ),
        (
            turn("", "gpt-5.6-sol", 1),
            "turn_context",
            r"\u0074urn_context",
        ),
        (
            json!({"type":"event_msg","payload":{"type":"task_started","turn_id":"escaped-turn",
            "collaboration_mode_kind":"default"}}),
            "task_started",
            r"\u0074ask_started",
        ),
        (sample(), "token_count", r"\u0074oken_count"),
    ];
    let mut file = fs::File::create(f.file("escaped.jsonl")).unwrap();
    for (row, label, escaped) in rows {
        let text = row.to_string().replace(label, escaped);
        assert!(text.contains(escaped));
        writeln!(file, "{text}").unwrap();
    }
    drop(file);
    clean(&f);
    assert_eq!(f.totals(), [100]);
    assert_eq!(
        f.scalar::<i64>(
            "select count(*) from ledger_usage_events join ledger_models using(model_id)
         join ledger_contexts using(context_id) where task_id='escaped-session'
         and model_key='gpt-5.6-sol' and turn_id='escaped-turn' and collaboration_mode='default'"
        ),
        1
    );
}

#[test]
fn marker_text_and_invalid_message_bytes_cannot_create_or_block_usage() {
    let f = setup();
    let file = f.file("markers.jsonl");
    append(
        &file,
        &[
            meta("markers"),
            json!({"type":"response_item","timestamp":TIME,
        "payload":{"session_meta":"turn_context","token_count":"task_started"}}),
        ],
    );
    clean(&f);
    assert!(f.totals().is_empty());
    let mut out = OpenOptions::new().append(true).open(&file).unwrap();
    out.write_all(br#"{"type":"response_item","payload":{"type":"message","text":""#)
        .unwrap();
    out.write_all(&[b'x'; 10_000]).unwrap();
    out.write_all(b"\xff\"}}\n").unwrap();
    drop(out);
    append(&file, &[sample()]);
    assert_eq!(clean(&f)["files_appended"], 1);
    assert_eq!(f.totals(), [100]);
}

#[test]
fn payload_discriminators_beyond_the_reader_prefix_are_not_skipped() {
    let f = setup();
    let target = f.home.join("target");
    let padded = |kind, payload| json!({"timestamp":TIME,"type":kind,"padding":"x".repeat(5000),"payload":payload});
    let event = padded("event_msg", sample()["payload"].clone());
    let call = padded(
        "response_item",
        json!({"type":"function_call",
        "arguments":json!({"workdir":target}).to_string()}),
    );
    assert!(event.to_string().find("token_count").unwrap() > 4096);
    assert!(call.to_string().find("function_call").unwrap() > 4096);
    append(&f.file("late.jsonl"), &[meta("late"), event, call]);
    clean(&f);
    assert_eq!(f.totals(), [100]);
    assert_eq!(
        f.scalar::<i64>("select count(*) from transition_candidates"),
        1
    );
    assert_eq!(
        f.scalar::<String>("select raw_path from transition_candidates"),
        target.to_str().unwrap()
    );
}

fn tail(path: &Path, bytes: &[u8]) {
    OpenOptions::new()
        .append(true)
        .open(path)
        .unwrap()
        .write_all(bytes)
        .unwrap();
}

#[test]
fn complete_unterminated_counter_is_checkpointed_and_reused() {
    let f = setup();
    let path = f.file("complete.jsonl");
    append(&path, &[meta("complete"), turn("a", "gpt-5.6-sol", 1)]);
    let mut row = token(100, 2);
    row["payload"]["info"]["total_token_usage"]["cache_write_input_tokens"] = json!(25);
    tail(&path, row.to_string().as_bytes());
    let cold = clean(&f);
    assert_eq!(cold["files_parsed"], 1);
    assert_eq!(cold["files_reused"], 0);
    assert!(f.path.is_file());
    assert_eq!(f.scalar::<i64>("select count(*) from files"), 1);
    assert_eq!(
        f.scalar::<String>("select path from files"),
        path.to_str().unwrap()
    );
    assert_eq!(
        f.scalar::<i64>("select estimated_sync_bytes from session_metadata"),
        path.metadata().unwrap().len() as i64 + 4096
    );
    assert_eq!(
        f.scalar::<i64>(
            "select count(*) from ledger_usage_events where task_id='complete'
        and usage_role='root' and cache_write_input_tokens=25"
        ),
        1
    );
    assert_eq!(f.totals(), [100]);
    assert_eq!(
        f.scalar::<i64>("select byte_offset from parser_checkpoints") as u64,
        path.metadata().unwrap().len()
    );
    let warm = clean(&f);
    assert_eq!(warm["files_reused"], 1);
    assert_eq!(warm["files_parsed"], 0);
    assert_eq!(warm["source_bytes_read"], 0);
    assert_eq!(f.totals(), [100]);
    assert_eq!(
        f.scalar::<i64>("select cache_write_input_tokens from ledger_usage_events"),
        25
    );
}

#[test]
fn incomplete_counter_finishes_once_without_a_trailing_newline() {
    let f = setup();
    let path = f.file("partial.jsonl");
    append(&path, &[meta("partial"), token(100, 1)]);
    let start = path.metadata().unwrap().len();
    let line = token(175, 2).to_string();
    let (a, b) = line.as_bytes().split_at(line.len() / 2);
    tail(&path, a);
    clean(&f);
    assert_eq!(f.totals(), [100]);
    assert_eq!(
        f.scalar::<i64>("select byte_offset from parser_checkpoints") as u64,
        start
    );
    tail(&path, b);
    assert_eq!(clean(&f)["files_appended"], 1);
    assert_eq!(f.totals(), [100, 75]);
    assert_eq!(
        f.scalar::<i64>("select byte_offset from parser_checkpoints") as u64,
        path.metadata().unwrap().len()
    );
    clean(&f);
    assert_eq!(f.totals(), [100, 75]);
}

#[test]
fn append_is_bounded_by_the_suffix_and_four_guard_windows() {
    for message_first in [true, false] {
        let f = setup();
        let file = f.file("large.jsonl");
        let message = json!({"type":"response_item","payload":{"type":"message","text":"x".repeat(2_000_000)}});
        append(&file, &[meta("large")]);
        if message_first {
            append(
                &file,
                &[message, turn("t", "gpt-5.6-sol", 1), token(100, 2)],
            );
        } else {
            append(&file, &[turn("t", "gpt-5.5", 1), token(100, 2)]);
            tail(&file, message.to_string().as_bytes());
        }
        clean(&f);
        let old = file.metadata().unwrap().len();
        let delta = if message_first { 25 } else { 50 };
        tail(&file, format!("\n{}", token(100 + delta, 3)).as_bytes());
        let suffix = file.metadata().unwrap().len() - old;
        let stats = clean(&f);
        assert_eq!(stats["files_appended"], 1);
        assert_eq!(stats["files_full_parsed"], 0);
        let bytes = stats["source_bytes_read"].as_u64().unwrap();
        assert!(bytes <= suffix + 4 * 64 * 1024, "{stats}, suffix {suffix}");
        assert!(bytes < old / 2);
        assert_eq!(f.totals(), [100, delta]);
    }
}

#[test]
fn growth_of_an_unterminated_file_appends_without_fallback() {
    let f = setup();
    let path = f.file("first.jsonl");
    append(&path, &[meta("first")]);
    tail(&path, token(100, 1).to_string().as_bytes());
    clean(&f);
    tail(&path, format!("\n{}", token(150, 2)).as_bytes());
    let stats = clean(&f);
    assert_eq!(stats["files_parsed"], 1);
    assert_eq!(stats["files_appended"], 1);
    assert_eq!(stats["files_full_parsed"], 0);
    assert_eq!(stats["append_fallbacks"], 0);
    assert_eq!(f.totals(), [100, 50]);
}

#[test]
fn missing_session_keeps_its_identity_and_usage_alongside_active_files() {
    let f = setup();
    let first = f.file("first.jsonl");
    append(&first, &[meta("first"), token(100, 1)]);
    append(&f.file("second.jsonl"), &[meta("second"), token(75, 1)]);
    clean(&f);
    fs::remove_file(first).unwrap();
    assert_eq!(clean(&f)["files_missing_retained"], 1);
    assert_eq!(f.totals(), [100, 75]);
    assert_eq!(
        f.scalar::<String>(
            "select group_concat(task_id,',') from
        (select task_id from ledger_usage_events join ledger_generations using(generation_id)
         where status='trusted' order by task_id)"
        ),
        "first,second"
    );
}

#[test]
fn moving_then_duplicating_an_identical_session_selects_only_the_active_copy() {
    let f = setup();
    let path = f.file("rollout-thread-1.jsonl");
    let archive = f
        .home
        .join("archived_sessions/2026/04/29/rollout-thread-1.jsonl");
    fs::create_dir_all(archive.parent().unwrap()).unwrap();
    append(&path, &[meta("thread-1"), token(100, 1)]);
    clean(&f);
    fs::rename(&path, &archive).unwrap();
    let stats = clean(&f);
    assert_eq!(stats["files_total"], 1);
    assert_eq!(stats["files_archived"], 1);
    assert_eq!(stats["files_missing_retained"], 0);
    assert_eq!(f.totals(), [100]);
    assert_eq!(
        f.scalar::<String>("select task_id from ledger_usage_events"),
        "thread-1"
    );

    let other = setup();
    let active = other.file("rollout-thread-1.jsonl");
    let saved = other.home.join("archived_sessions/rollout-thread-1.jsonl");
    fs::create_dir_all(saved.parent().unwrap()).unwrap();
    fs::copy(&archive, &active).unwrap();
    fs::copy(&archive, &saved).unwrap();
    assert_eq!(clean(&other)["files_total"], 1);
    assert_eq!(
        other.scalar::<String>("select path from files"),
        active.to_str().unwrap()
    );
    assert_eq!(other.totals(), [100]);
}

#[test]
fn invalid_utf8_reports_the_offending_file_without_losing_other_sessions() {
    let f = setup();
    append(&f.file("good.jsonl"), &[meta("good"), token(100, 1)]);
    let bad = f.file("bad.jsonl");
    append(&bad, &[meta("bad")]);
    tail(&bad, b"\xff\xfe\n");
    assert_eq!(f.capture()["file_errors"], 1);
    assert_eq!(f.totals(), [100]);
    assert_eq!(
        f.scalar::<String>("select task_id from ledger_usage_events"),
        "good"
    );
    assert_eq!(
        f.scalar::<String>("select path from files where error<>''"),
        bad.to_str().unwrap()
    );
}
