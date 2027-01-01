mod common;
use common::*;
use serde_json::json;
use std::fs;

#[test]
fn gap_anchors_and_restarts_then_replays_exactly() {
    let f = setup();
    let (base, page) = f.corpus();
    let original = fs::read(&base).unwrap();
    fs::remove_file(&base).unwrap();
    assert_eq!(f.capture()["file_errors"], 0);
    assert_eq!(f.totals(), [30]);
    assert_eq!(f.state()["history_gap_ordinal"], 5);
    assert!(f.state()["history_boundary_digest"].is_null());
    assert_eq!(
        f.scalar::<String>("select stale_reason from ledger_sources"),
        "paginated_history_opening_counter_unavailable"
    );
    append(&page, &[token(150, 6), token(180, 7)]);
    assert_eq!(f.capture()["files_appended"], 1);
    assert_eq!(f.totals(), [30, 30]);
    let rev = f.revision();
    assert_eq!(f.capture()["source_bytes_read"], 0);
    assert_eq!(rev, f.revision());
    fs::write(base, original).unwrap();
    let result = f.capture();
    assert_eq!(result["file_errors"], 0, "{result}");
    assert_eq!(f.totals(), [100, 20, 30, 30]);
    assert!(f.state().get("history_gap_ordinal").is_none());
    assert_eq!(
        f.state()["history_boundary_digest"].as_str().unwrap().len(),
        64
    );
    assert_eq!(
        f.scalar::<i64>("select count(*) from ledger_generations where status='superseded'"),
        1
    );
    assert_eq!(f.capture()["source_bytes_read"], 0);
}

#[test]
fn malformed_nonmonotone_and_replayed_gap_counters_do_not_bridge() {
    let f = setup();
    let (base, page) = f.corpus();
    fs::remove_file(base).unwrap();
    let mut bad = token(300, 6);
    bad["payload"]["info"]["total_token_usage"]["input_tokens"] = json!(0);
    append(
        &page,
        &[
            bad,
            token(310, 7),
            token(325, 8),
            token(500, 8),
            token(520, 9),
            token(550, 10),
            token(450, 11),
            token(470, 12),
        ],
    );
    assert_eq!(f.capture()["file_errors"], 0);
    assert_eq!(f.totals(), [30, 15, 30, 20]);
}

#[test]
fn missing_base_rebind_validates_then_suppresses_replayed_context() {
    for gap in [true, false] {
        let f = setup();
        let (base, page) = f.corpus();
        if gap {
            fs::remove_file(&base).unwrap();
        }
        f.capture();
        if !gap {
            fs::remove_file(&base).unwrap();
        }
        let mut totals = f.totals();
        replace(
            &page,
            &[
                turn("new", "next", 6),
                token(175, 7),
                token(175, 8),
                token(240, 9),
            ],
        );
        let stats = f.capture();
        assert_eq!(stats["files_appended"], 1, "{stats}");
        totals.extend([25, 65]);
        assert_eq!(f.totals(), totals);
        assert_eq!(f.state()["rebound_ordinal"], 9);
        append(
            &page,
            &[turn("old", "old", 6), token(175, 7), token(275, 10)],
        );
        assert_eq!(f.capture()["files_appended"], 1);
        totals.push(35);
        assert_eq!(f.totals(), totals);
        assert_eq!(f.scalar::<String>("select model_key from ledger_usage_events join ledger_models using(model_id) order by event_id desc limit 1"),"next");
        append(&page, &[token(270, 11), token(300, 12)]);
        assert_eq!(f.capture()["file_errors"], 1);
        assert_eq!(f.totals(), totals);
        assert_eq!(f.state()["rebound_ordinal"], 10);
    }
}

#[test]
fn short_or_conflicting_page_never_replaces_trusted_copy() {
    let f = setup();
    let (_base, page) = f.corpus();
    f.capture();
    let archive = f.home.join("archived_sessions");
    fs::create_dir(&archive).unwrap();
    let mirror = archive.join(page.file_name().unwrap());
    fs::copy(&page, &mirror).unwrap();
    append(&mirror, &[token(175, 6)]);
    assert_eq!(f.capture()["file_errors"], 0);
    assert_eq!(f.capture()["source_bytes_read"], 0);
    assert_eq!(f.totals(), [100, 20, 30, 25]);
    fs::remove_file(&mirror).unwrap();
    assert_eq!(f.capture()["file_errors"], 1);
    assert_eq!(f.totals(), [100, 20, 30, 25]);
    let rev = f.revision();
    assert_eq!(f.capture()["file_errors"], 1);
    assert_eq!(rev, f.revision());
    fs::copy(&page, &mirror).unwrap();
    append(&mirror, &[token(175, 6)]);
    append(&page, &[token(199, 6)]);
    assert_eq!(f.capture()["file_errors"], 1);
    assert_eq!(f.totals(), [100, 20, 30, 25]);
}

#[test]
fn damaged_proofs_cannot_authorize_rebinding() {
    for sql in [
        "delete from usage_records where record_index=0 and file_key like 'codex-usage:page:%'",
        "update usage_records set model='other' where file_key like 'codex-usage:page:%'",
        "delete from parser_checkpoints where file_key like 'codex-usage:page:%'",
        "update parser_checkpoints set state_json=json_remove(state_json,'$.history_dependencies') where file_key like 'codex-usage:page:%'",
        "update ledger_generations set boundary_sha256='changed' where record_count=2",
        "insert into schema_meta select 'history-invalidation-pending:'||file_key,'1' from files where file_key like 'codex-usage:page:%'",
    ] {
        let f = setup();
        let (base, page) = f.corpus();
        f.capture();
        fs::remove_file(base).unwrap();
        replace(&page, &[token(200, 6)]);
        f.open().execute_batch(sql).unwrap();
        assert_eq!(f.capture()["file_errors"], 1, "{sql}");
        assert_eq!(f.totals(), [100, 20, 30]);
    }
}

#[test]
fn recursively_resolves_empty_intermediate_and_rejects_compaction() {
    let f = setup();
    let root = f.rollout(THREAD);
    let mid = f.rollout("33333333-3333-4333-8333-333333333333");
    let page = f.rollout(PAGE);
    append(&root, &[header(None), token(200, 1)]);
    append(&mid, &[header(Some(boundary(THREAD, 2, &root)))]);
    let reference = json!({"thread_id":"33333333-3333-4333-8333-333333333333","end_byte_offset":0,"end_ordinal_exclusive":2});
    append(
        &page,
        &[header(Some(reference)), token(200, 3), token(225, 4)],
    );
    assert_eq!(f.capture()["file_errors"], 0);
    assert_eq!(f.totals(), [200, 25]);
    fs::remove_file(&root).unwrap();
    fs::remove_file(&mid).unwrap();
    append(&page, &[token(300, 5)]);
    assert_eq!(f.capture()["files_appended"], 1);
    assert_eq!(f.totals(), [200, 25, 75]);
    let other = setup();
    let root = other.rollout(THREAD);
    append(
        &root,
        &[
            header(None),
            token(100, 1),
            json!({"type":"compacted","ordinal":2}),
        ],
    );
    append(
        &other.rollout(PAGE),
        &[header(Some(boundary(THREAD, 3, &root))), token(150, 4)],
    );
    assert_eq!(other.capture()["file_errors"], 1);
    assert_eq!(
        other.scalar::<String>("select error from files where error!=''"),
        "paginated_history_replay_boundary_unresolved"
    );
    assert_eq!(other.totals(), [100]);
}

#[test]
fn present_but_short_predecessor_does_not_become_a_gap() {
    let f = setup();
    let (base, _) = f.corpus();
    let size = base.metadata().unwrap().len();
    fs::OpenOptions::new()
        .write(true)
        .open(&base)
        .unwrap()
        .set_len(size - 1)
        .unwrap();
    let stats = f.capture();
    assert_eq!(stats["file_errors"], 1);
    assert_eq!(f.totals(), [100]);
    assert_eq!(
        f.scalar::<String>("select error from ledger_sources where is_stale"),
        "paginated_history_source_unavailable"
    );
}

fn resumed_page() -> (Fixture, std::path::PathBuf) {
    let f = setup();
    let (base, page) = f.corpus();
    fs::remove_file(base).unwrap();
    f.capture();
    replace(&page, &[turn("one", "next", 6), token(175, 7)]);
    assert_eq!(f.capture()["files_appended"], 1);
    assert_eq!(f.totals(), [30, 25]);
    assert_eq!(f.state()["rebound_ordinal"], 7);
    (f, page)
}

fn chunk(page: &std::path::Path, data: &[u8]) {
    use std::io::Write;
    fs::OpenOptions::new()
        .append(true)
        .open(page)
        .unwrap()
        .write_all(data)
        .unwrap();
}

fn compact() -> String {
    format!(r#"{{"timestamp":"{TIME}","ordinal":9,"type":"compacted","payload":{{"message":""#)
}

#[test]
fn resumed_compaction_crosses_quanta_without_releasing_an_unfinished_ordinal() {
    let (f, page) = resumed_page();
    let mut first = compact();
    first.push_str("SENSITIVE_FRAGMENT");
    first.push_str(&"z".repeat((16 << 20) - first.len() - 1));
    first.push('\u{2028}');
    chunk(&page, first.as_bytes());
    let stats = f.capture();
    assert_eq!(stats["file_errors"], 0, "{stats}");
    assert_eq!(stats["baseline_pending"], true);
    assert_eq!(f.state()["rebound_ordinal"], 7);
    assert_eq!(f.totals(), [30, 25]);
    assert!(!f.state().to_string().contains("SENSITIVE_FRAGMENT"));
    chunk(
        &page,
        br#"","replacement_history":[{"type":"event_msg","payload":{"type":"token_count"}}]}}"#,
    );
    let incomplete = f.capture();
    assert_eq!(incomplete["file_errors"], 0);
    assert_eq!(
        incomplete["pending_files"], 1,
        "unclosed ordinal must stay pending"
    );
    assert_eq!(incomplete["baseline_pending"], false);
    assert_eq!(f.capture()["source_bytes_read"], 0);
    assert_eq!(f.state()["rebound_ordinal"], 7);
    assert_eq!(f.totals(), [30, 25]);
    chunk(&page, b"\n");
    append(
        &page,
        &[turn("replayed", "wrong", 8), token(175, 9), token(200, 10)],
    );
    assert_eq!(f.capture()["file_errors"], 0);
    assert_eq!(f.totals(), [30, 25, 25]);
    assert_eq!(f.state()["current_model"], "next");
    assert_eq!(f.state()["rebound_ordinal"], 10);
    assert_eq!(f.state()["row_drain"], json!({}));
    assert_eq!(f.capture()["source_bytes_read"], 0);
}

#[test]
fn interrupted_compaction_rejects_late_discriminators_and_invalid_json() {
    for tail in [
        r#""},"type":"event_msg"}"#,
        r#""},false}"#,
        r#""},"\u006frdinal":77}"#,
        r#"\q"}}"#,
        r#"","a":[0,]}}"#,
    ] {
        let (f, page) = resumed_page();
        chunk(
            &page,
            format!("{}{}", compact(), "x".repeat(5000)).as_bytes(),
        );
        let limits = usage_ingest::CaptureLimits {
            file_bytes: 4096,
            batch_bytes: 4096,
        };
        let stats =
            usage_ingest::capture_with_limits(&mut f.open(), &f.home, false, limits, &[]).unwrap();
        assert_eq!(stats["file_errors"], 0, "{stats}");
        chunk(&page, format!("{tail}\n").as_bytes());
        append(&page, &[token(200, 10)]);
        assert_eq!(f.capture()["file_errors"], 1, "{tail}");
        assert_eq!(f.totals(), [30, 25]);
        assert_eq!(f.state()["rebound_ordinal"], 7);
    }
}

#[test]
fn moved_replacement_stays_incomplete_until_the_opening_source_returns() {
    let f = setup();
    let (base, page) = f.corpus();
    let folder = f.home.join("archived_sessions");
    fs::create_dir(&folder).unwrap();
    let source = folder.join(page.file_name().unwrap());
    fs::rename(&page, &source).unwrap();
    assert_eq!(f.capture()["file_errors"], 0);
    let original = fs::read(&base).unwrap();
    fs::remove_file(&base).unwrap();
    fs::copy(&source, &page).unwrap();
    fs::remove_file(&source).unwrap();
    append(&page, &[turn("next", "gpt-6.2-sol", 6), token(170, 7)]);
    for _ in 0..2 {
        let stats = f.capture();
        assert_eq!(stats["file_errors"], 1, "missing opening accepted: {stats}");
        assert_eq!(stats["baseline_pending"], false);
        assert_eq!(f.totals(), [100, 20, 30]);
        assert_eq!(
            f.scalar::<i64>(
                "select is_stale from ledger_sources where source_key like 'codex-usage:page:%'"
            ),
            1
        );
    }
    fs::write(base, original).unwrap();
    for _ in 0..3 {
        let stats = f.capture();
        assert_eq!(stats["file_errors"], 0, "{stats}");
        if stats["baseline_pending"] == false {
            break;
        }
    }
    let mut totals = f.totals();
    totals.sort();
    assert_eq!(totals, [20, 20, 30, 100]);
    assert_eq!(f.capture()["source_bytes_read"], 0);
}
