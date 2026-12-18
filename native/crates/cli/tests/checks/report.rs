use super::*;

fn report(f: &Fixture, name: &str, options: &[&str]) -> String {
    let dest = f.dir.path().join(format!("{name}.html"));
    let mut args = vec![
        "report",
        "--timezone",
        "UTC",
        "--output",
        dest.to_str().unwrap(),
    ];
    args.extend(options);
    f.ok(&args);
    fs::read_to_string(dest).unwrap()
}

fn check_columns(
    row: &str,
    id: &str,
    bytes: u64,
    descendants: u64,
    count: u64,
    state: &str,
    share: f64,
) {
    assert!(row.contains(&format!("<code>{}...</code>", &id[..12])));
    assert!(row.contains(&format!(r#"<td class="num">{bytes} B</td>"#)));
    assert!(row.contains(&format!(
        r#"<td class="num">{descendants} B ({count})</td>"#
    )));
    assert!(row.contains(&format!("<td>{state}</td>")));
    assert!(row.contains(&format!(r#"<td class="num">{share:.1}%</td>"#)));
}

#[test]
fn same_titles_keep_id_state_counts_and_filtered_share() {
    let f = Fixture::new();
    let first = "active-root-01234";
    let second = "archive-root-56789";
    f.seed(first, "/repo/one", 100, false);
    f.seed(second, "/repo/two", 75, true);
    let child = f.file("child", true);
    write(
        &child,
        &[
            json!({"type":"session_meta","payload":{"id":"child","source":{
        "subagent":{"thread_spawn":{"parent_thread_id":first}}}}}),
        ],
    );
    write(&f.home.join("session_index.jsonl"),&[first,second].map(|id|
        json!({"id":id,"thread_name":"Same <task> & 'quotes'","updated_at":"2026-04-29T10:10:00Z"})));
    let html = report(&f, "mixed", &["--range", "all"]);
    assert!(html.contains("Files scanned: 3 | Archived files included: 2"));
    assert!(html.contains("across 3 files (2 archived included)"));
    assert!(html.contains("History amplification is unknown for 2 task trees"));
    assert_eq!(
        html.matches(r#"class="storage-task-title">Same &lt;task&gt; &amp; &#x27;quotes&#x27;"#)
            .count(),
        2
    );
    for view in ["usage", "task-storage"] {
        assert!(html.contains(&format!("href=\"#report-view-{view}\"")));
        assert!(html.contains(&format!("id=\"report-view-{view}\"")));
    }
    let usage = html.find(r#"id="report-usage""#).unwrap();
    let storage = html.find(r#"id="report-task-storage""#).unwrap();
    assert!(usage < storage);
    assert!(!html[..storage].contains("data-storage-tree-id="));
    let row = |id: &str| {
        html.split_once(&format!(r#"data-storage-tree-id="{id}""#))
            .unwrap()
            .1
            .split_once("</tr>")
            .unwrap()
            .0
    };
    let root = fs::metadata(f.file(first, false)).unwrap().len();
    let archived = fs::metadata(f.file(second, true)).unwrap().len();
    let worker = fs::metadata(child).unwrap().len();
    let total = (root + archived + worker) as f64;
    check_columns(
        row(first),
        first,
        root,
        worker,
        1,
        "Active + Archived",
        (root + worker) as f64 / total * 100.,
    );
    check_columns(
        row(second),
        second,
        archived,
        0,
        0,
        "Archived",
        archived as f64 / total * 100.,
    );
    let selected = report(
        &f,
        "selected",
        &["--range", "all", "--project-key", "/repo/one"],
    );
    assert!(selected.contains(first));
    assert!(!selected.contains(second));
    assert!(selected.contains("100.0%"));
    assert!(selected.contains("across 2 files (1 archived included)"));
    let empty = report(
        &f,
        "unmatched",
        &["--range", "all", "--project-key", "/not-here"],
    );
    assert!(empty.contains("No task storage was found for the selected projects."));
    assert!(!empty.contains("data-storage-tree-id="));
}

#[test]
fn transitions_only_for_selected_records_without_command_receipts() {
    let f = Fixture::new();
    moved(&f);
    f.seed("other", "/repo/other", 40, false);
    let matched = report(
        &f,
        "matched",
        &["--range", "all", "--project-key", "example/moved"],
    );
    let title = "<h2>Project Transitions</h2>";
    assert_eq!(matched.matches(title).count(), 1);
    assert!(matched.contains("Usage is split at verified local repository switch points."));
    assert!(matched.contains(
        r#"<td>start</td><td>moved</td><td>2026-04-29T10:05:00+00:00</td><td class="num">100</td>"#
    ));
    assert!(!matched.contains("verified repo path"));
    assert!(!matched.contains("href=\"command:"));
    for (name, args) in [
        (
            "unrelated",
            &["--range", "all", "--project-key", "/repo/other"][..],
        ),
        ("disabled", &["--range", "all", "--no-auto-transitions"]),
        (
            "earlier",
            &[
                "--range",
                "custom",
                "--start-date",
                "2026-04-28",
                "--end-date",
                "2026-04-28",
            ],
        ),
    ] {
        let html = report(&f, name, args);
        assert!(!html.contains(title), "{name}");
        if name == "earlier" {
            assert!(html.contains("No Codex usage was found for this report range."));
            assert!(html.contains("Task Storage Details"));
        }
    }
    let db =
        usage_ledger::open_reader(&f.home.join(".codex-usage/cli/usage-cache.sqlite3")).unwrap();
    let receipts: i64 = db
        .query_row("select count(*) from rendered_reports", [], |r| r.get(0))
        .unwrap();
    assert_eq!(receipts, 0);
}

#[test]
fn chart_is_bounded_while_details_remain_complete() {
    let f = Fixture::new();
    for i in 0..15 {
        f.seed(&format!("tree-{i:02}"), "/repo/large", 15 - i, false);
    }
    let html = report(&f, "chart", &["--range", "all"]);
    assert_eq!(html.matches("data-storage-tree-id=").count(), 15);
    assert_eq!(html.matches(r#"class="storage-bar-row""#).count(), 12);
    assert!(html.contains(r#"aria-label="Largest task storage trees""#));
    assert!(html.contains("History amplification is unknown for 15 task trees"));
}
