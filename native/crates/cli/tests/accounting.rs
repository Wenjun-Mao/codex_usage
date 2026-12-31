//! Check each consumer against the fixture, not against another implementation.
mod common;
use common::*;

#[path = "checks/export_contract.rs"]
mod export_contract;

#[test]
fn summary_threads_transitions() {
    let f = Fixture::new();
    priced(&f);
    f.seed("second", "/repo/second", 555, true);
    moved(&f);
    write(
        &f.file("unknown", false),
        &[
            serde_json::json!({"type":"session_meta","timestamp":"2026-05-01T00:00:00Z","payload":{
            "id":"unknown","cwd":"/repo/name,with,commas"}}),
            turn("t1", "unlisted"),
            token("2026-05-01T00:00:01Z", 123),
        ],
    );
    // The move splits 300 into 100 + 200, never 100 + 300.
    for (by, mut expected) in [
        ("day", vec![975, 123]),
        ("hour", vec![975, 123]),
        ("project", vec![120, 555, 100, 200, 123]),
        ("session", vec![120, 555, 300, 123]),
        ("model", vec![975, 123]),
    ] {
        let summary = f.json(&[
            "summary",
            "--timezone",
            "America/Toronto",
            "--range",
            "all",
            "--by",
            by,
            "--json",
        ]);
        let mut totals = summary["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["usage"]["total_tokens"].as_u64().unwrap())
            .collect::<Vec<_>>();
        expected.sort_unstable();
        totals.sort_unstable();
        assert_eq!(totals, expected, "{by}");
        let total = &summary["total"];
        assert_eq!(total["usage"]["total_tokens"], 1098);
        assert_eq!(total["usage"]["ordinary_input_tokens"], 1043);
        assert_eq!(total["cost"]["unpriced_tokens"], 123);
        if by == "day" {
            assert_eq!(summary["rows"][1]["key"], "2026-04-30");
        }
    }
    let csv = f.ok(&["summary", "--by", "project", "--range", "all", "--csv"]);
    assert!(csv.contains("\"name,with,commas\",1,123,"));
    let terminal = f.ok(&["summary", "--by", "model", "--range", "all"]);
    for (model, tokens) in [("gpt-5.5", "975"), ("unlisted", "123")] {
        assert!(
            terminal
                .lines()
                .any(|line| line.split_whitespace().take(2).eq([model, tokens]))
        );
    }
    let moves = f.json(&["transitions", "suggest", "--json"]);
    assert_eq!(moves["project_transitions"].as_array().unwrap().len(), 1);
    let threads = f.json(&["threads", "--json"]);
    assert_eq!(threads["threads"].as_array().unwrap().len(), 4);
    let selected = f.ok(&["threads", "--project-key", "example/moved"]);
    assert!(selected.contains("thread-1") && !selected.contains("session-1"));
}

#[test]
fn storage_snapshot() {
    let f = Fixture::new();
    f.seed("a", "/repo/demo", 50, false);
    f.seed("b", "/repo/other", 250, true);
    let bytes: u64 = [("a", false), ("b", true)]
        .into_iter()
        .map(|(id, archive)| std::fs::metadata(f.file(id, archive)).unwrap().len())
        .sum();
    let snapshot = f.json(&["storage", "snapshot", "--json"]);
    assert_eq!(snapshot["totals"]["total_bytes"], bytes);
    assert_eq!(snapshot["totals"]["descendant_bytes"], 0);
    assert_eq!(snapshot["task_trees"].as_array().unwrap().len(), 2);
    let terminal = f.ok(&["storage", "snapshot"]);
    assert!(terminal.contains("Files: 2"));
    assert!(terminal.contains("Descendants 0 B"));
    assert!(terminal.contains(" | demo |") && terminal.contains(" | other |"));
}
