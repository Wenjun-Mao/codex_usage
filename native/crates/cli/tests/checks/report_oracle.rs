//! Compare actual exported files, independently of the native JSON and
//! storage formatters. Both CLIs see the same synthetic session/index bytes.
use super::{Fixture, moved, oracle, write};
use serde_json::json;
use std::fs;

fn render(f: &Fixture, python: bool, options: &[&str]) -> String {
    let path = f.dir.path().join(if python {
        "reference.html"
    } else {
        "native.html"
    });
    let mut args = vec!["report", "--timezone", "UTC", "--theme", "night"];
    if !options.contains(&"--range") {
        args.extend(["--range", "all"]);
    }
    args.extend_from_slice(options);
    args.extend(["--output", path.to_str().unwrap()]);
    if python {
        oracle(f, &args);
    } else {
        f.ok(&args);
    }
    let html = fs::read_to_string(&path).unwrap();
    fs::remove_file(path).unwrap();
    if python {
        super::python_text(html)
    } else {
        html
    }
}

fn fragment<'a>(doc: &'a str, from: &str, until: &str) -> &'a str {
    let (_, tail) = doc
        .split_once(from)
        .unwrap_or_else(|| panic!("missing {from}"));
    tail.split_once(until)
        .unwrap_or_else(|| panic!("missing {until}"))
        .0
}

// Bound test logs even if a large table differs in just one cell.
fn check_fragment(native: &str, reference: &str, start: &str, end: &str, options: &[&str]) {
    let got = fragment(native, start, end).trim();
    let expected = fragment(reference, start, end).trim();
    if got != expected {
        let offset = got
            .chars()
            .zip(expected.chars())
            .take_while(|(a, b)| a == b)
            .count();
        let around = |s: &str| {
            s.chars()
                .skip(offset.saturating_sub(75))
                .take(200)
                .collect::<String>()
        };
        panic!(
            "difference in {start} at character {offset}, {options:?}:\nnative: {}\npython: {}",
            around(got),
            around(expected)
        );
    }
}

fn compare(f: &Fixture, options: &[&str], moves: usize) {
    let reference = render(f, true, options);
    let native = render(f, false, options);
    // The dashboard can add sections, but the standalone file must not
    // silently omit any of the Python report's accounting surfaces.
    let sections = regex::Regex::new(r#"data-report-section="[^"]+""#).unwrap();
    for tag in sections.find_iter(&reference) {
        assert!(
            native.contains(tag.as_str()),
            "missing {} in {options:?}",
            tag.as_str()
        );
    }
    let heading = "<h2>Project Transitions</h2>";
    assert_eq!(
        reference.matches(heading).count(),
        moves,
        "oracle fixture: {options:?}"
    );
    assert_eq!(native.matches(heading).count(), moves, "{options:?}");
    if moves != 0 {
        assert_eq!(
            fragment(&native, heading, "</section>"),
            fragment(&reference, heading, "</section>")
        );
    }
    for (start, end) in [
        (r#"<section id="report-task-storage""#, "</main>"),
        ("Projects: ", "</nav>"),
        (r#"<div class="usage-view-context">"#, "</div></div>"),
        (r#"<section class="kpis""#, "</section>"),
    ] {
        check_fragment(&native, &reference, start, end, options);
    }
    for (start, end) in [
        (
            r#"<section class="project-economics-benchmark""#,
            "</section>",
        ),
        (r#"<div class="project-economics-projects""#, "</section>"),
        ("API USD excludes ", "</p>"),
        ("No price data is available for ", "</p>"),
        ("No Codex usage was found for this report range.", "</p>"),
    ] {
        assert_eq!(
            native.contains(start),
            reference.contains(start),
            "{options:?}, {start}"
        );
        if reference.contains(start) {
            check_fragment(&native, &reference, start, end, options);
        }
    }
    for html in [&native, &reference] {
        assert!(html.contains(r#"<main class="report-shell">"#));
        assert!(html.contains(r#"id="report-view-task-storage""#));
        assert!(html.contains(r#"id="report-view-usage""#));
        let generated = fragment(html, "Generated ", "</div>");
        assert_eq!(
            chrono::DateTime::parse_from_rfc3339(generated)
                .unwrap()
                .offset()
                .local_minus_utc(),
            0
        );
        assert!(!html.contains("<script") && !html.contains("href=\"command:"));
    }
    for id in ["daily-details", "hourly-details", "project-details"] {
        let start = format!("data-report-section=\"{id}\"");
        if reference.contains(&start) {
            check_fragment(&native, &reference, &start, "</section>", options);
        }
    }
}

#[test]
#[ignore = "requires the local Python reference environment"]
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
    compare(&f, &[], 0);
    let html = render(&f, false, &[]);
    assert!(html.contains("API USD excludes 123 tokens"));
    assert!(html.contains("No price data is available for 123 tokens"));
}

#[test]
#[ignore = "requires the local Python reference environment"]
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
    compare(&f, &[], 1);
    compare(&f, &["--project-key", "/repo/demo"], 0);
    compare(&f, &["--project-key", "example/moved"], 1);
    compare(&f, &["--project-key", "/repo/missing"], 0);
    compare(&f, &["--no-auto-transitions"], 0);
    compare(&f, &["--range", "today"], 0);
}

#[test]
#[ignore = "requires the local Python reference environment"]
fn retained_file_disclosure() {
    let f = Fixture::new();
    f.seed("gone", "/repo/old", 20, false);
    f.seed("archive", "/repo/archive", 35, true);
    compare(&f, &[], 0);
    fs::remove_file(f.file("gone", false)).unwrap();
    compare(&f, &[], 0);
    let html = render(&f, false, &[]);
    assert!(html.contains("Retained missing files: 1"));
    assert!(
        html.contains("Newer token details may be unavailable until source files are restored")
    );
    assert!(!html.contains("data-storage-tree-id=\"gone\""));
}

#[test]
#[ignore = "requires the local Python reference environment"]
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
            oracle(&f, &args);
            f.ok(&args);
        }
    }
    compare(&f, &[], 0);
}

#[test]
#[ignore = "requires the local Python reference environment"]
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
    compare(&f, &[], 0);
}

#[test]
#[ignore = "requires the local Python reference environment"]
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
    compare(&f, &[], 1);
    let selected = ["--project-key", "example/replacement"];
    compare(&f, &selected, 1);
    let html = render(&f, false, &selected);
    let rows = fragment(&html, "<h2>Project Transitions</h2>", "</section>");
    assert!(rows.contains("<td>old-project</td><td>replacement</td>"));
    assert!(rows.contains("2026-04-29T10:07:00.321000+00:00"));
    assert!(!rows.contains("moved"));
    assert!(!html.contains("verified repo path"));
}
