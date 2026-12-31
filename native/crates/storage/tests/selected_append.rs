mod support;
use serde_json::json;
use support::*;
use usage_storage::{analyze, snapshot};

#[test]
fn only_selected_tree_is_reanalyzed_and_incomplete_records_are_not_charged() {
    let temp = home();
    let h = temp.path();
    let p = task(
        h,
        "sessions/2026/one",
        json!({"id":"root","git":{"repository_url":"git@github.com:Org/Repo.git"}}),
    );
    append(
        &p,
        format!(
            "{{\"type\":\"compacted\",\"payload\":{{\"image_url\":\"data:image/{}\",\"url\": \"data:application/pdf\"}}}}\n",
            "x".repeat(400_000)
        ),
    );
    task(h, "sessions/two", json!({"id":"two"}));
    task(h, "archived_sessions/copy", json!({"id":"two"}));
    task(
        h,
        "sessions/guardian",
        json!({"id":"sub","source":{"subagent":{"other":"guardian"}},"session_id":"two"}),
    );
    for (id, parent) in [
        ("subsub", "sub"),
        ("missing", "nobody"),
        ("A", "B"),
        ("B", "A"),
    ] {
        task(
            h,
            &format!("sessions/{id}"),
            json!({"id":id,"source":{"subagent":{"thread_spawn":{"parent_thread_id":parent}}}}),
        );
    }
    std::fs::write(h.join("sessions/bad.jsonl"), "unclassified\n").unwrap();
    std::fs::write(
        h.join("session_index.jsonl"),
        "{\"id\":\"root\",\"thread_name\":\"Example\"}\n",
    )
    .unwrap();
    let before = snapshot(h, &[]).unwrap();
    let selected = || snapshot(h, &["Org/REPO".into()]).unwrap();
    let size = p.metadata().unwrap().len();
    assert_eq!(before["totals"]["physical_file_count"], 9);
    assert_eq!(selected()["totals"]["physical_file_count"], 1);
    assert_eq!(selected()["totals"]["total_bytes"], size);
    for (index, (extra, status, compacted)) in [
        ("", "complete", 1),
        ("", "complete", 1),
        ("{\"type\":\"compacted\"}", "partial", 1),
        ("\n", "complete", 2),
        ("{bad}\n", "partial", 2),
    ]
    .into_iter()
    .enumerate()
    {
        if !extra.is_empty() {
            append(&p, extra);
        }
        let result = analyze(h, "root").unwrap();
        if index == 1 {
            assert_eq!(result["analysis"]["files_unchanged"], 1);
            assert_eq!(result["analysis"]["source_bytes_read"], 0);
        }
        let filtered = selected();
        let row = &filtered["task_trees"][0];
        assert_eq!(row["root_task_id"], "root");
        assert_eq!(row["analysis_status"], status);
        assert_eq!(row["compacted_record_count"], compacted);
        assert_eq!(row["total_bytes"], p.metadata().unwrap().len());
        assert_eq!(
            row["compacted_bytes"],
            result["task_tree"]["compacted_bytes"]
        );
        assert!(row["compacted_bytes"].as_u64().unwrap() >= 400_000);
    }
    assert!(db(h).exists());
}
