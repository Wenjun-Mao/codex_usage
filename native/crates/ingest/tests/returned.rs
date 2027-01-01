//! The earlier cache kept usage when a file disappeared, but
//! removed all path candidates without clearing the checkpoint's count.
mod common;
use common::*;
use serde_json::json;
use std::path::PathBuf;
use usage_ingest::{CaptureLimits, capture_with_limits};

fn candidate(n: u8) -> serde_json::Value {
    json!({"type":"response_item","timestamp":TIME,
        "payload":{"type":"function_call","arguments":{"workdir":format!("/work/project-{n}")}}})
}

fn returned(old_writer: bool, initial_page: bool) -> (Fixture, PathBuf) {
    let f = setup();
    let (path, head) = if initial_page {
        (f.rollout(THREAD), header(None))
    } else {
        (f.file("returned.jsonl"), meta("returned"))
    };
    let body = json!({"type":"compacted","payload":{"message":"x".repeat(11500)}});
    append(
        &path,
        &[
            head,
            candidate(1),
            body,
            token(100, 1),
            candidate(2),
            token(125, 2),
        ],
    );
    assert_eq!(f.capture()["file_errors"], 0);
    assert_eq!(
        f.scalar::<i64>("select next_candidate_index from parser_checkpoints"),
        2
    );
    let db = f.open();
    if old_writer {
        db.execute_batch(
            "delete from schema_meta where key glob 'native-*';
            update parser_checkpoints set state_json=json_remove(state_json,
            '$.history_dependencies','$.history_boundary_digest',
            '$.root_metadata.history_mode','$.metadata.history_mode')",
        )
        .unwrap();
    }
    db.execute_batch("delete from transition_candidates;
        update session_metadata set is_missing=1;
        update files set error='stale append checkpoint: inconsistent stored generation';
        update ledger_sources set is_stale=1,stale_reason='stale append checkpoint: inconsistent stored generation'").unwrap();
    drop(db);
    (f, path)
}

#[test]
fn returned_legacy_paths_need_a_complete_prefix_before_new_usage_is_visible() {
    for initial_page in [false, true] {
        let (f, path) = returned(true, initial_page);
        append(&path, &[candidate(3), token(180, 3)]);
        let limits = CaptureLimits {
            file_bytes: 4096,
            batch_bytes: 4096,
        };
        let mut installed = false;
        for n in 0..8 {
            let stats = capture_with_limits(&mut f.open(), &f.home, false, limits, &[]).unwrap();
            assert_eq!(stats["file_errors"], 0, "{stats}");
            if stats["rebuilt_files"] == 1 {
                assert!(n >= 3);
                installed = true;
                break;
            }
            assert_eq!(stats["baseline_pending"], true);
            assert_eq!(f.totals(), [100, 25]);
            assert_eq!(
                f.scalar::<i64>("select count(*) from transition_candidates"),
                0
            );
        }
        assert!(installed);
        assert_eq!(f.totals(), [100, 25, 55]);
        assert_eq!(f.scalar::<String>("select group_concat(raw_path,'|') from (select raw_path from transition_candidates order by candidate_index)"),
        "/work/project-1|/work/project-2|/work/project-3");
        assert_eq!(
            f.scalar::<i64>("select count(*) from ledger_generations where status='superseded'"),
            1
        );
        assert_eq!(f.capture()["source_bytes_read"], 0);
    }
}

#[test]
fn missing_transition_repair_rejects_partial_modern_or_different_prefixes() {
    for damage in [
        "partial",
        "modern",
        "borrow",
        "counter",
        "normalized",
        "label",
        "owner",
        "last-counter",
        "not-missing",
        "guard",
    ] {
        let (f, path) = returned(damage != "modern", false);
        let db = f.open();
        let change=match damage {
            "partial"=>"insert into transition_candidates select file_key,0,'',0,'returned','/work/partial','x' from files",
            "modern"=>"select 1",
            "borrow"=>"update parser_checkpoints set next_candidate_index=3",
            "counter"=>"update usage_records set input_tokens=90,total_tokens=90 where record_index=0;
                update ledger_usage_events set input_tokens=90,total_tokens=90 where source_record_index=0",
            "normalized"=>"update ledger_usage_events set input_tokens=90,total_tokens=90 where source_record_index=0",
            "label"=>"update usage_records set project_label='Other project' where record_index=0",
            "last-counter"=>"update parser_checkpoints set state_json=json_set(state_json,'$.previous_usage.total_tokens',285)",
            "not-missing"=>"update session_metadata set is_missing=0",
            "owner"=>"update parser_checkpoints set state_json=json_set(state_json,'$.root_session_id','foreign')",
            _=>"update ledger_generations set head_sha256=lower(hex(zeroblob(32)));update parser_checkpoints set head_sha256=lower(hex(zeroblob(32)))"
        };
        db.execute_batch(change).unwrap();
        drop(db);
        append(&path, &[candidate(3), token(180, 3)]);
        let before = f.totals();
        let n = f.scalar::<i64>("select count(*) from transition_candidates");
        let stats = f.capture();
        assert_eq!(stats["file_errors"], 1, "{damage}: {stats}");
        if matches!(
            damage,
            "label" | "last-counter" | "borrow" | "counter" | "normalized"
        ) {
            for _ in 0..2 {
                let repeat = f.capture();
                assert_eq!(repeat["file_errors"], 1, "{damage}: {repeat}");
                assert_eq!(
                    repeat["source_bytes_read"], 0,
                    "unchanged refusal: {damage}"
                );
                assert_eq!(repeat["baseline_pending"], false);
            }
            append(&path, &[token(190, 4)]);
            let changed = f.capture();
            assert_eq!(
                changed["file_errors"], 1,
                "changed file bypassed proof: {damage}"
            );
            assert!(
                changed["source_bytes_read"].as_i64().unwrap() > 0,
                "must retry changed source: {damage}"
            );
        }
        assert_eq!(f.totals(), before);
        assert_eq!(
            f.scalar::<i64>("select count(*) from transition_candidates"),
            n
        );
        assert_eq!(
            f.scalar::<i64>("select count(*) from ledger_generations"),
            1
        );
    }
}
