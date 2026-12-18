use super::{MOVES, storage, write_usage};
use serde_json::json;

#[test]
fn amplification_and_diagnostics_do_not_require_large_test_files() {
    let gib = 1_u64 << 30;
    let tree = json!({
        "root_task_id":"root-123456\u{e9}7",
        "title":"test <tree>","project_key":"project & alias","project_label":"",
        "root_bytes":2*gib,"descendant_bytes":11*gib,"descendant_count":32,
        "total_bytes":13*gib,"share":1.0,"active_file_count":30,"archived_file_count":3,
        "has_missing_root":false,"has_relationship_cycle":false,"duplicate_file_count":0,
        "metadata_diagnostics":["conflicting \"title\"","<error>"],
        "is_large_root":true,"is_large_tree":true,"analysis_status":"complete",
        "compacted_bytes":8*gib,"embedded_media_occurrence_count":1200,
        "has_history_amplification":true,"has_media_amplification":true,
        "has_active_root_history_risk":true
    });
    let snapshot = json!({"schema_version":4,"totals":{"physical_file_count":33,"total_bytes":13*gib},
        "task_trees":[tree],"diagnostics":["clipped <metadata>"]});
    let mut html = String::new();
    storage::render(&mut html, snapshot).unwrap();
    for value in [
        "13.00 GiB across 33 files (3 archived included)",
        "History amplification detected in 1 task tree: 8.00 GiB is repeated compacted history.",
        "Inline media appears 1,200 times inside compacted history.",
        "High inherited root",
        "Large task tree",
        "Inline media",
        "Active root history risk",
        r#"title="conflicting &quot;title&quot;; &lt;error&gt;""#,
        "Snapshot diagnostics: clipped &lt;metadata&gt;",
        "test &lt;tree&gt;",
        "project &amp; alias",
        "<code>root-123456\u{e9}...</code>",
    ] {
        assert!(html.contains(value), "{value}");
    }
    assert!(!html.contains("amplification is unknown"));
    assert!(!html.contains("<error>"));
}

#[test]
fn unexpected_dashboard_markup_cannot_publish_unfiltered_moves() {
    for usage in [
        format!("{MOVES}unterminated"),
        format!("{MOVES}</section>{MOVES}</section></section>"),
        "<section><h2>Project Transitions</h2>wrong scope</section></section>".to_owned(),
    ] {
        assert!(write_usage(&mut String::new(), &usage, &[]).is_err());
    }
    let mut doc = String::new();
    let rule = json!({"source_label":"<before>","target_label":"after & now","effective_from":"2026-04-29T01:00:00+00:00","confidence":100});
    write_usage(&mut doc, "summary</section>", &[rule]).unwrap();
    assert!(doc.contains("<td>&lt;before&gt;</td><td>after &amp; now</td>"));
    assert_eq!(doc.matches(MOVES).count(), 1);
}
