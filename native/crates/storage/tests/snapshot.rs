mod support;
use serde_json::{Value, json};
use std::fs;
use support::*;
use usage_storage::snapshot;

fn tree<'a>(s: &'a Value, id: &str) -> &'a Value {
    s["task_trees"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["root_task_id"] == id)
        .unwrap()
}

#[test]
fn tree_order_uses_all_bytes_then_title_then_identity() {
    let temp = home();
    let h = temp.path();
    // Equal-length JSON for all twelve tied roots; reverse creation and title order.
    for i in (0..12).rev() {
        let id = format!("p{i:02}");
        let file = task(h, &format!("sessions/{id}"), json!({"id":id}));
        append(&file, " ".repeat(100));
    }
    fs::write(
        h.join("session_index.jsonl"),
        "{\"id\":\"p11\",\"title\":\"alpha\"}\n{\"id\":\"p10\",\"title\":\"ALPHA\"}\n",
    )
    .unwrap();
    task(h, "sessions/top", json!({"id":"top"}));
    let sub = task(
        h,
        "archived_sessions/sub",
        json!({"id":"sub","source":{"subagent":{"thread_spawn":{"parent_thread_id":"top"}}}}),
    );
    append(&sub, " ".repeat(1000));
    let result = snapshot(h, &[]).unwrap();
    let rows = result["task_trees"].as_array().unwrap();
    let keys = rows
        .iter()
        .map(|t| t["root_task_id"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        keys,
        [
            "top", "p10", "p11", "p00", "p01", "p02", "p03", "p04", "p05", "p06", "p07", "p08",
            "p09"
        ]
    );
    assert!(rows[0]["root_bytes"].as_u64() < rows[1]["root_bytes"].as_u64());
}

#[test]
fn physical_bytes_roles_aliases_and_titles() {
    let temp = home();
    let h = temp.path();
    let a = task(
        h,
        "sessions/2026/root",
        json!({"id":"A","cwd":"/work/Example","git":{"repository_url":"git@github.com:Org/Repo.git"}}),
    );
    let b = task(
        h,
        "archived_sessions/backup",
        json!({"id":"A","cwd":"/wrong"}),
    );
    let c = task(
        h,
        "archived_sessions/worker",
        json!({"id":"B","source":{"subagent":{"thread_spawn":{"parent_thread_id":" A "}}},"parent_thread_id":"wrong"}),
    );
    let d = task(
        h,
        "sessions/guardian",
        json!({"id":"C","source":{"subagent":{"other":"guardian"}},"session_id":"B"}),
    );
    let other = task(
        h,
        "sessions/fork",
        json!({"id":"D","forked_from_id":"A","session_id":"A","parent_thread_id":"A","source":"subagent"}),
    );
    let index = h.join("session_index.jsonl");
    fs::write(&index,"{\"id\":\"A\",\"thread_name\":\"New\",\"updated_at\":\"2026-11-01T00:00:00Z\"}\n{\"id\":\"A\",\"title\":\"Old\"}\n").unwrap();
    let n = |p: &std::path::Path| p.metadata().unwrap().len();
    let selected = n(&a) + n(&b) + n(&c) + n(&d);
    let all = snapshot(h, &[]).unwrap();
    assert!(db(h).is_file());
    assert_eq!(all["totals"]["physical_file_count"], 5);
    assert_eq!(all["totals"]["total_bytes"], selected + n(&other));
    assert_eq!(all["totals"]["task_tree_count"], 2);
    let root = tree(&all, "A");
    assert_eq!(root["root_bytes"], n(&a) + n(&b));
    assert_eq!(root["descendant_bytes"], n(&c) + n(&d));
    assert_eq!(root["descendant_count"], 2);
    assert_eq!(root["duplicate_file_count"], 1);
    assert_eq!(root["project_aliases"], json!(["/work/example"]));
    assert_eq!(root["title"], "New");
    append(
        &index,
        "{\"id\":\"A\",\"title\":\"Renamed\",\"updated_at\":\"2026-11-01T00:00:00Z\"}\n",
    );
    for alias in [
        "ORG/REPO",
        "/WORK/EXAMPLE/",
        "https://github.com/org/repo.git",
    ] {
        let s = snapshot(h, &[alias.to_owned()]).unwrap();
        assert_eq!(s["totals"]["total_bytes"], selected);
        assert_eq!(s["roots"][0]["storage_state"], "archived");
        assert_eq!(s["roots"][1]["jsonl_count"], 2);
        assert_eq!(tree(&s, "A")["title"], "Renamed");
        assert_eq!(tree(&s, "A")["share"], 1.0);
    }
    fs::remove_file(b).unwrap();
    assert_eq!(
        tree(&snapshot(h, &[]).unwrap(), "A")["duplicate_file_count"],
        0
    );
}

#[test]
fn no_recursive_parent_walk_or_synthetic_key_collisions() {
    let temp = home();
    let h = temp.path();
    for (id, parent) in [
        ("b", "a"),
        ("a", "b"),
        ("c", "a"),
        ("d", "gone"),
        ("e", "gone"),
        ("f", ""),
    ] {
        task(
            h,
            &format!("sessions/{id}"),
            json!({"id":id,"source":{"subagent":{}},"parent_thread_id":parent}),
        );
    }
    task(h, "sessions/real", json!({"id":"cycle:a"}));
    task(h, "sessions/second", json!({"id":"missing:gone"}));
    let s = snapshot(h, &[]).unwrap();
    assert_eq!(s["diagnostics"], json!(["task_relationship_cycle"]));
    assert_eq!(tree(&s, ":cycle:a")["descendant_count"], 3);
    assert_eq!(tree(&s, "cycle:a")["has_relationship_cycle"], false);
    assert_eq!(tree(&s, ":missing:gone")["descendant_count"], 2);
    assert_eq!(tree(&s, "missing:f")["has_missing_root"], true);
    assert_eq!(s["totals"]["physical_file_count"], 8);
    assert_eq!(s["totals"]["task_tree_count"], 5);
}

#[test]
fn bounded_header_fallback_and_sparse_thresholds() {
    let temp = home();
    let h = temp.path();
    let a = task(h, "sessions/root", json!({"id":"a"}));
    let b = task(
        h,
        "sessions/child",
        json!({"id":"b","parent_thread_id":"a","source":{"subagent":{}}}),
    );
    for (p, n) in [(a, 1u64), (b, 9)] {
        fs::OpenOptions::new()
            .write(true)
            .open(p)
            .unwrap()
            .set_len(n << 30)
            .unwrap();
    }
    fs::write(h.join("sessions/bad.jsonl"), vec![b'a'; (1 << 20) + 1]).unwrap();
    fs::write(h.join("sessions/empty.jsonl"), []).unwrap();
    task(
        h,
        "sessions/page",
        json!({"id":"bad-page","history_base":{"end_byte_offset":5}}),
    );
    // Block cache creation. Snapshot must still conserve every byte.
    fs::write(h.join(".codex-usage"), []).unwrap();
    let s = snapshot(h, &[]).unwrap();
    assert_eq!(
        s["diagnostics"],
        json!([
            "paginated_history_invalid_reference",
            "session_meta_limit_exceeded",
            "session_meta_missing"
        ])
    );
    let t = tree(&s, "a");
    assert_eq!(t["total_bytes"], 10u64 << 30);
    assert_eq!(t["large_descendant_bytes"], 9u64 << 30);
    assert_eq!(t["is_large_root"], true);
    assert_eq!(t["is_large_tree"], true);
    assert_eq!(t["has_history_amplification"], false);
    assert_eq!(tree(&s, "empty")["analysis_coverage"], 1.0);
    assert!(usage_storage::analyze(h, "a").is_err());
}

#[cfg(unix)]
#[test]
fn ignore_symlinks_and_do_not_follow_cache_links() {
    use std::os::unix::fs::symlink;
    let temp = home();
    let h = temp.path();
    let path = task(h, "sessions/task", json!({"id":"safe"}));
    symlink(path, h.join("sessions/linked.jsonl")).unwrap();
    symlink(h.join("sessions"), h.join("archived_sessions")).unwrap();
    fs::create_dir(h.join("other")).unwrap();
    symlink(h.join("other"), h.join(".codex-usage")).unwrap();
    let s = snapshot(h, &[]).unwrap();
    assert_eq!(s["totals"]["physical_file_count"], 1);
    assert_eq!(s["roots"].as_array().unwrap().len(), 1);
    assert!(fs::read_dir(h.join("other")).unwrap().next().is_none());
}
