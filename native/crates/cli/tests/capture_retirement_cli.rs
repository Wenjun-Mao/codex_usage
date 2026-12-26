//! Exercise the public JSON consumers of captured, synthetic sessions.
#[expect(dead_code, reason = "shared CLI fixtures include unused scenarios")]
mod common;

use common::{Fixture, token, turn, write};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};

fn summary(f: &Fixture, group: &str) -> Value {
    f.json(&[
        "summary",
        "--range",
        "all",
        "--timezone",
        "UTC",
        "--by",
        group,
        "--json",
    ])
}

fn session(model: &str, events: &[Value]) -> Fixture {
    let f = Fixture::new();
    let mut context = turn("turn-1", model);
    context["timestamp"] = json!("2026-04-29T09:59:30Z");
    let mut rows = vec![
        json!({"timestamp":"2026-04-29T09:59:00Z","type":"session_meta",
               "payload":{"id":"session-1","cwd":"/repo/demo"}}),
        context,
    ];
    rows.extend_from_slice(events);
    write(&f.file("session-1", false), &rows);
    f
}

#[test]
fn model_summary_json_includes_nested_cost_and_credit_totals() {
    let mut event = token("2026-04-29T10:00:00Z", 1_100_000);
    let usage = &mut event["payload"]["info"]["total_token_usage"];
    usage["input_tokens"] = json!(1_000_000);
    usage["cached_input_tokens"] = json!(250_000);
    usage["output_tokens"] = json!(100_000);
    let f = session("gpt-5.3-codex", &[event]);
    let data = summary(&f, "model");
    assert_eq!(data["rows"].as_array().unwrap().len(), 1);
    assert_eq!(data["rows"][0]["key"], "gpt-5.3-codex");
    for row in [&data["rows"][0], &data["total"]] {
        assert_eq!(row["cost"]["total_usd"], 2.75625);
        assert_eq!(row["cost"]["unpriced_tokens"], 0);
        assert_eq!(row["credits"]["total_credits"], 68.90625);
        assert_eq!(row["credits"]["uncached_input_credits"], 32.8125);
        assert_eq!(row["credits"]["unpriced_tokens"], 0);
    }
}

#[test]
fn utc_summary_keys_and_deltas_cross_midnight_in_order() {
    let f = session(
        "gpt-5.5",
        &[
            token("2026-04-28T23:55:00Z", 100),
            token("2026-04-29T00:05:00Z", 150),
        ],
    );
    for (group, keys) in [
        ("day", ["2026-04-28", "2026-04-29"]),
        ("hour", ["2026-04-28 23:00", "2026-04-29 00:00"]),
    ] {
        let data = summary(&f, group);
        let rows = data["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        for (row, (key, delta)) in rows.iter().zip(keys.into_iter().zip([100, 50])) {
            assert_eq!(row["key"], key);
            assert_eq!(row["usage"]["total_tokens"], delta);
        }
    }
}

const ORIGIN: &str = "https://example.invalid/Team/Ops-Board.git";

fn checkout(f: &Fixture, name: &str, origin: &str) -> PathBuf {
    let path = f.home.parent().unwrap().join(name);
    fs::create_dir_all(path.join(".git")).unwrap();
    fs::write(
        path.join(".git/config"),
        format!("[remote \"origin\"]\n\turl = {origin}\n"),
    )
    .unwrap();
    path
}

fn suggestions(f: &Fixture, files: usize) -> Value {
    let data = f.json(&["transitions", "suggest", "--json"]);
    assert_eq!(data["files_scanned"], files);
    assert_eq!(data["project_transitions"], json!([]));
    data
}

fn unbilled_workdir(f: &Fixture, path: &Path, malformed_prefix: bool) -> Value {
    let mut meta = json!({"type":"session_meta","timestamp":"2026-05-23T21:00:00Z",
                          "payload":{"id":"thread-1"}});
    let prefix = if malformed_prefix {
        meta["payload"]["cwd"] = json!(r"D:\old\synthetic");
        "{malformed json\n"
    } else {
        ""
    };
    let call = json!({"type":"response_item","timestamp":"2026-05-23T21:06:45Z",
        "payload":{"type":"function_call",
        "arguments":json!({"workdir":path,"command":"Get-Location"}).to_string()}});
    let dir = f.home.join("sessions/2026/05/23");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("thread-1.jsonl"),
        format!("{prefix}{meta}\n{call}\n"),
    )
    .unwrap();

    let data = suggestions(f, 1);
    let cache = f.home.join(".codex-usage/cli/usage-cache.sqlite3");
    let db = usage_ledger::open_reader(&cache).unwrap();
    let count: i64 = db
        .query_row("select count(*) from ledger_usage_events", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 0);
    let mut q = db
        .prepare(
            "select c.thread_id, c.timestamp_us, c.source, c.raw_path, g.status
             from transition_candidates c left join ledger_sources s on s.source_key=c.file_key
             left join ledger_generations g using(source_id)",
        )
        .unwrap();
    let mut rows = q.query([]).unwrap();
    let row = rows.next().unwrap().unwrap();
    assert_eq!(row.get::<_, String>(0).unwrap(), "thread-1");
    assert_eq!(row.get::<_, i64>(1).unwrap(), 1_779_570_405_000_000);
    assert_eq!(
        row.get::<_, String>(2).unwrap(),
        "jsonl:response_item:function_call_workdir"
    );
    assert_eq!(row.get::<_, String>(3).unwrap(), path.to_str().unwrap());
    assert_eq!(row.get::<_, String>(4).unwrap(), "trusted");
    assert!(rows.next().unwrap().is_none());
    data
}

#[test]
fn unbilled_function_workdirs_verify_once_after_bad_json_or_with_spaces() {
    for (name, malformed) in [("ops-board", true), ("ops board", false)] {
        let f = Fixture::new();
        let path = checkout(&f, name, ORIGIN);
        let data = unbilled_workdir(&f, &path, malformed);
        assert_eq!(data["observations_count"], 1, "{name}");

        // Suggest only exposes a count. Resolve the same raw path with the
        // CLI's checkout lookup without adding a billable predecessor.
        let filtered = f.json(&[
            "summary",
            "--range",
            "all",
            "--json",
            "--project-key",
            path.to_str().unwrap(),
        ]);
        assert_eq!(
            filtered["project_keys"],
            json!(["https://example.invalid/team/ops-board"])
        );
        assert_eq!(filtered["rows"], json!([]));
    }
}

#[test]
fn state_only_prompts_do_not_verify_without_a_checkout_cwd() {
    let f = Fixture::new();
    let path = checkout(&f, "ops-board", ORIGIN);
    let repo = path.to_str().unwrap();
    let db = rusqlite::Connection::open(f.home.join("state_5.sqlite")).unwrap();
    db.execute_batch(
        "create table threads(id text primary key, created_at integer, updated_at integer,
         cwd text, title text, first_user_message text, preview text)",
    )
    .unwrap();
    db.execute(
        "insert into threads values('thread-1',1779570405000,1779570405000,'',?1,?2,?3)",
        [
            format!("Task in `{repo}`"),
            format!("Work in repo `{repo}`"),
            format!("Preview path {repo}"),
        ],
    )
    .unwrap();
    assert_eq!(suggestions(&f, 0)["observations_count"], 0);
    db.execute("update threads set cwd=?1", [repo]).unwrap();
    assert_eq!(suggestions(&f, 0)["observations_count"], 1);
}

#[test]
fn malformed_origin_and_missing_checkout_each_fail_observation_verification() {
    for (name, origin, expected) in [
        ("valid", Some(ORIGIN), 1),
        ("bad-origin", Some("http://[broken"), 0),
        ("missing", None, 0),
    ] {
        let f = Fixture::new();
        let path = match origin {
            Some(url) => checkout(&f, name, url),
            None => f.home.parent().unwrap().join(name),
        };
        assert_eq!(path.exists(), origin.is_some());
        let data = unbilled_workdir(&f, &path, false);
        assert_eq!(data["observations_count"], expected, "{name}");
    }
}
