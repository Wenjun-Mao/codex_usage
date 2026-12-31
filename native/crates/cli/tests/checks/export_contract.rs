//! Validate exported HTML using the known rows, including empty selections.
use super::{Fixture, moved, write};
use serde_json::json;
use std::fs;

fn render(f: &Fixture, options: &[&str]) -> String {
    let path = f.dir.path().join("native.html");
    let mut args = vec!["report", "--timezone", "UTC", "--theme", "night"];
    if !options.contains(&"--range") {
        args.extend(["--range", "all"]);
    }
    args.extend_from_slice(options);
    args.extend(["--output", path.to_str().unwrap()]);
    f.ok(&args);
    let html = fs::read_to_string(&path).unwrap();
    fs::remove_file(path).unwrap();
    html
}

fn fragment<'a>(doc: &'a str, from: &str, until: &str) -> &'a str {
    let (_, tail) = doc
        .split_once(from)
        .unwrap_or_else(|| panic!("missing {from}"));
    tail.split_once(until)
        .unwrap_or_else(|| panic!("missing {until}"))
        .0
}

fn check(f: &Fixture, options: &[&str], moves: usize) -> String {
    let html = render(f, options);
    assert_eq!(
        html.matches("<h2>Project Transitions</h2>").count(),
        moves,
        "{options:?}"
    );
    let missing = options.contains(&"--project-key") && !options.contains(&"/repo/demo");
    assert_eq!(
        html.matches(r#"data-report-section="task-storage""#)
            .count(),
        1
    );
    assert_eq!(
        html.contains(r#"data-report-section="task-storage-details""#),
        !missing,
        "{options:?}"
    );
    assert_eq!(
        html.contains("No task storage was found for the selected projects."),
        missing
    );
    let empty = options.contains(&"/repo/missing") || options.contains(&"2026-04-27");
    assert_eq!(
        html.contains("No Codex usage was found for this report range."),
        empty
    );
    if !empty {
        for id in [
            "agent-activity",
            "project-breakdown",
            "model-mix",
            "daily-details",
            "project-details",
        ] {
            let start = format!(r#"data-report-section="{id}""#);
            let body = fragment(&html, &start, "</section>");
            assert!(body.contains("<tr"), "{id} in {options:?}");
        }
    }
    assert!(html.contains(r#"<main class="report-shell">"#));
    assert!(html.contains(r#"id="report-view-task-storage""#));
    assert!(html.contains(r#"id="report-view-usage""#));
    let generated = fragment(&html, "Generated ", "</div>");
    assert_eq!(
        chrono::DateTime::parse_from_rfc3339(generated)
            .unwrap()
            .offset()
            .local_minus_utc(),
        0
    );
    assert!(!html.contains("<script") && !html.contains("href=\"command:"));
    html
}

#[test]
fn mixed_price_coverage_and_economics() {
    let f = Fixture::new();
    super::priced(&f);
    write(
        &f.file("unknown", false),
        &[
            json!({"type":"session_meta","timestamp":"2026-04-29T10:00:00Z",
                "payload":{"id":"unknown","cwd":"/repo/demo"}}),
            super::turn("unknown-turn", "unlisted"),
            super::token("2026-04-29T10:05:00Z", 123),
        ],
    );
    let html = check(&f, &[], 0);
    assert!(html.contains("API USD excludes 123 tokens"));
    assert!(html.contains("No price data is available for 123 tokens"));
}

#[test]
fn same_title_trees_and_project_transitions() {
    let f = Fixture::new();
    moved(&f);
    let id = "first-root-123456";
    let other = "other-root-123456";
    f.seed(id, "/repo/demo", 14, false);
    f.seed(other, "/repo/demo", 625, true);
    write(
        &f.file("child", true),
        &[json!({
            "timestamp":"2026-04-29T10:00:00Z","type":"session_meta",
            "payload":{"id":"child","source":{"subagent":{"thread_spawn":{"parent_thread_id":id}}}}
        })],
    );
    let title = "Two <titles> & \"quotes\"";
    write(
        &f.home.join("session_index.jsonl"),
        &[
            json!({"id":id,"thread_name":title,"updated_at":"2026-04-29T10:08:00Z"}),
            json!({"id":other,"thread_name":title,"updated_at":"2026-04-29T10:09:00Z"}),
        ],
    );
    check(&f, &[], 1);
    check(&f, &["--project-key", "/repo/demo"], 0);
    check(&f, &["--project-key", "example/moved"], 1);
    check(&f, &["--project-key", "/repo/missing"], 0);
    check(&f, &["--no-auto-transitions"], 0);
    check(
        &f,
        &[
            "--range",
            "custom",
            "--start-date",
            "2026-04-27",
            "--end-date",
            "2026-04-27",
        ],
        0,
    );
}

#[test]
fn retained_file_disclosure() {
    let f = Fixture::new();
    f.seed("gone", "/repo/old", 20, false);
    f.seed("archive", "/repo/archive", 35, true);
    check(&f, &[], 0);
    fs::remove_file(f.file("gone", false)).unwrap();
    let html = check(&f, &[], 0);
    assert!(html.contains("Retained missing files: 1"));
    assert!(
        html.contains("Newer token details may be unavailable until source files are restored")
    );
    assert!(!html.contains("data-storage-tree-id=\"gone\""));
}

#[test]
fn completed_partial_and_unknown_storage() {
    use std::io::Write;
    let f = Fixture::new();
    for id in ["complete", "partial", "unknown"] {
        f.seed(id, "/repo/demo", 20, false);
        if id == "complete" {
            fs::OpenOptions::new()
                .append(true)
                .open(f.file(id, false))
                .unwrap()
                .write_all(b"\n")
                .unwrap();
        }
        if id != "unknown" {
            let args = ["storage", "analyze", "--tree-id", id, "--json"];
            f.ok(&args);
        }
    }
    let html = check(&f, &[], 0);
    for (id, state) in [
        ("complete", "complete"),
        ("partial", "partial"),
        ("unknown", "not_analyzed"),
    ] {
        assert!(
            html.contains(&format!(
                r#"data-storage-tree-id="{id}" data-storage-analysis-status="{state}""#
            )),
            "{state}"
        );
    }
}

#[test]
fn missing_root_cycle_duplicate_and_chart_limit() {
    let f = Fixture::new();
    for id in 0..13 {
        f.seed(&format!("small-{id:02}"), "/repo/demo", id + 1, false);
    }
    for (id, parent) in [("a", "b"), ("b", "a"), ("child", "absent")] {
        write(
            &f.file(id, false),
            &[
                json!({"type":"session_meta","timestamp":"2026-04-29T10:00:00Z",
            "payload":{"id":id,"cwd":"/repo/demo","source":{"subagent":{"thread_spawn":{"parent_thread_id":parent}}}}}),
            ],
        );
    }
    fs::create_dir_all(f.home.join("archived_sessions")).unwrap();
    fs::copy(f.file("small-01", false), f.file("copy", true)).unwrap();
    let html = check(&f, &[], 0);
    for flag in ["Root missing", "Relationship cycle", "1 duplicate file"] {
        assert!(html.contains(flag), "{flag}");
    }
    assert_eq!(html.matches(r#"class="storage-bar-row""#).count(), 12);
}

#[test]
fn two_independent_moves_keep_only_selected_explanation() {
    let f = Fixture::new();
    moved(&f);
    let other = f.dir.path().canonicalize().unwrap().join("replacement");
    fs::create_dir_all(other.join(".git")).unwrap();
    fs::write(
        other.join(".git/config"),
        "[remote \"origin\"]\n url = https://github.com/example/replacement.git\n",
    )
    .unwrap();
    write(
        &f.file("other", false),
        &[
            json!({"type":"session_meta","timestamp":"2026-04-29T10:00:00Z",
            "payload":{"id":"other","cwd":"/repo/old-project","git":{"repository_url":"https://github.com/example/old-project.git"}}}),
            super::turn("t1", "gpt-5.5"),
            super::token("2026-04-29T10:00:02Z", 33),
            json!({"type":"response_item","timestamp":"2026-04-29T10:07:00.321Z","payload":{
            "type":"function_call","arguments":json!({"workdir":other}).to_string()}}),
            super::turn("t2", "gpt-5.5"),
            super::token("2026-04-29T10:10:02Z", 92),
        ],
    );
    check(&f, &[], 1);
    let selected = ["--project-key", "example/replacement"];
    let html = check(&f, &selected, 1);
    let rows = fragment(&html, "<h2>Project Transitions</h2>", "</section>");
    assert!(rows.contains("<td>old-project</td><td>replacement</td>"));
    assert!(rows.contains("2026-04-29T10:07:00.321000+00:00"));
    assert!(!rows.contains("moved"));
    assert!(!html.contains("verified repo path"));
}
