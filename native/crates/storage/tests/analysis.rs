mod support;
use rusqlite::Connection;
use serde_json::json;
use std::fs;
use support::*;
use usage_storage::{analyze, analyze_with_progress, snapshot};

#[test]
fn streaming_privacy_and_guarded_append() {
    let temp = home();
    let h = temp.path();
    let path = task(
        h,
        "sessions/a",
        json!({"id":"root","base_instructions":"PRIVATE_PROMPT","git":{"repository_url":"https://user:TESTSECRET@example.org/org/a.git?token=FAKE"}}),
    );
    let media = format!(
        "{{\"type\":\"compacted\",\"payload\":{{\"message\":\"{}\",\"image_url\":\"data:image/png;PRIVATE_CONTENT\"}}}}\n",
        "x".repeat(2_000_000)
    );
    append(&path, &media);
    append(
        &path,
        "{\"type\":\"response_item\",\"payload\":{\"url\":\"data:image/1\"}}\n",
    );
    let full = analyze(h, "root").unwrap();
    let tree = &full["task_tree"];
    assert_eq!(tree["compacted_bytes"], media.len());
    assert_eq!(tree["media_compacted_record_count"], 1);
    assert_eq!(tree["embedded_media_occurrence_count"], 1);
    assert_eq!(tree["analysis_status"], "complete");
    assert_eq!(tree["project_key"], "https://example.org/org/a");
    let raw = fs::read(db(h)).unwrap();
    for secret in ["PRIVATE_PROMPT", "PRIVATE_CONTENT", "TESTSECRET", "FAKE"] {
        assert!(!full.to_string().contains(secret));
        assert!(!raw.windows(secret.len()).any(|v| v == secret.as_bytes()));
    }
    let warm = analyze(h, "root").unwrap();
    assert_eq!(warm["analysis"]["source_bytes_read"], 0);
    assert_eq!(warm["analysis"]["files_unchanged"], 1);
    let size = path.metadata().unwrap().len();
    append(&path, r#"{"type":"compacted","payload":{}}"#);
    let pending = analyze(h, "root").unwrap();
    assert_eq!(pending["task_tree"]["analysis_status"], "partial");
    assert_eq!(pending["task_tree"]["analyzed_bytes"], size);
    assert_eq!(pending["task_tree"]["compacted_record_count"], 1);
    append(&path, b"\n");
    let finished = analyze(h, "root").unwrap();
    assert_eq!(finished["analysis"]["files_appended"], 1);
    assert!(finished["analysis"]["source_bytes_read"].as_u64().unwrap() < size);
    assert_eq!(finished["task_tree"]["compacted_record_count"], 2);
    let bytes = fs::read_to_string(&path)
        .unwrap()
        .replacen("\"compacted\"", "\"event_msg\"", 1);
    fs::write(&path, bytes).unwrap();
    append(&path, "{bad}\n");
    let changed = analyze(h, "root").unwrap();
    assert_eq!(changed["analysis"]["append_fallbacks"], 1);
    assert_eq!(changed["task_tree"]["compacted_record_count"], 1);
    assert_eq!(changed["task_tree"]["analysis_status"], "partial");
    assert_eq!(changed["task_tree"]["analysis_coverage"], 1.0);
}

#[test]
fn atomic_tree_publication_and_archive_changes() {
    let temp = home();
    let h = temp.path();
    let a = task(h, "sessions/a", json!({"id":"a"}));
    let b = task(
        h,
        "archived_sessions/b",
        json!({"id":"b","parent_thread_id":"a","source":{"subagent":{}}}),
    );
    task(h, "sessions/unrelated", json!({"id":"other"}));
    let mut events = Vec::new();
    let first = analyze_with_progress(h, "a", |p| events.push(p)).unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[1]["completed_files"], 2);
    assert_eq!(
        events[1]["completed_bytes"],
        first["analysis"]["source_bytes_read"]
    );
    assert_eq!(events[1]["total_bytes"], first["task_tree"]["total_bytes"]);
    let conn = Connection::open(db(h)).unwrap();
    let count = || {
        conn.query_row(
            "SELECT count(*),sum(compacted_record_count) FROM storage_content_diagnostics",
            [],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
        )
        .unwrap()
    };
    assert_eq!(count(), (2, 0));
    for file in [&a, &b] {
        append(file, "{\"type\":\"compacted\"}\n");
    }
    conn.execute_batch(
        "CREATE TRIGGER reject_second BEFORE INSERT ON storage_content_diagnostics
        WHEN (SELECT SUM(compacted_record_count) FROM storage_content_diagnostics)>0
        BEGIN SELECT RAISE(ABORT,'test failure'); END;",
    )
    .unwrap();
    assert!(analyze(h, "a").is_err());
    assert_eq!(count(), (2, 0));
    conn.execute_batch("DROP TRIGGER reject_second;").unwrap();
    let result = analyze_with_progress(h, "a", |p| {
        if p["completed_files"] == 2 {
            append(&a, "{\"type\":\"event_msg\"}\n");
        }
    });
    assert!(result.is_err());
    assert_eq!(count(), (2, 0));
    let after = analyze(h, "a").unwrap();
    assert_eq!(after["analysis"]["full_scans"], 1);
    assert_eq!(after["analysis"]["files_appended"], 1);
    assert_eq!(count(), (2, 2));
    fs::remove_file(b).unwrap();
    snapshot(h, &[]).unwrap();
    assert_eq!(count(), (1, 1));
}

#[test]
fn replaced_file_cannot_inherit_a_positive_claim() {
    let temp = home();
    let h = temp.path();
    let p = task(h, "sessions/a", json!({"id":"a"}));
    append(&p, "{\"type\":\"compacted\"}\n");
    let old = p.metadata().unwrap();
    analyze(h, "a").unwrap();
    fs::rename(&p, h.join("old")).unwrap();
    let p = task(h, "sessions/a", json!({"id":"a"}));
    append(&p, "{\"type\":\"event_msg\"}\n");
    fs::File::options()
        .write(true)
        .open(&p)
        .unwrap()
        .set_modified(old.modified().unwrap())
        .unwrap();
    assert_eq!(p.metadata().unwrap().len(), old.len());
    let s = snapshot(h, &[]).unwrap();
    assert_ne!(s["task_trees"][0]["analysis_status"], "complete");
    let result = analyze(h, "a").unwrap();
    assert_eq!(result["analysis"]["full_scans"], 1);
    assert_eq!(result["task_tree"]["compacted_record_count"], 0);
}
