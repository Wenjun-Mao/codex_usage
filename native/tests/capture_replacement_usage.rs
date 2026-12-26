#[path = "../crates/ingest/tests/common/mod.rs"]
mod common;

use common::{Fixture, append, meta, setup, token, turn};
use serde_json::{Value, json};
use usage_query::{Selection, Usage, summarize, visit};

fn count(time: &str, input: i64, cached: i64, write: i64, output: i64) -> Value {
    json!({"type":"event_msg","timestamp":time,"payload":{"type":"token_count",
        "info":{"total_token_usage":{"input_tokens":input,"cached_input_tokens":cached,
        "cache_write_input_tokens":write,"output_tokens":output,"total_tokens":input+output}}}})
}

fn session(id: &str, cwd: &str) -> Value {
    let mut row = meta(id);
    row["payload"]["cwd"] = json!(cwd);
    row
}

#[derive(Debug, PartialEq)]
struct Response {
    task: String,
    project: String,
    model: String,
    turn: String,
    sub: bool,
    tokens: usage_query::Tokens,
}

fn report(f: &Fixture, range: &str) -> (Usage, Vec<Response>) {
    let mut db = f.open();
    let tx = db.transaction().unwrap();
    let s = Selection::parse(
        &serde_json::from_value(json!({"range":[range]})).unwrap(),
        &json!({"timezone":"UTC"}),
        "2026-04-29T12:00:00Z".parse().unwrap(),
    )
    .unwrap();
    let prices = usage_account::price_book(&tx).unwrap();
    let mut rows = vec![];
    visit(&tx, &s, &prices, |e| {
        rows.push(Response {
            task: e.task.into(),
            project: e.project.key.clone(),
            model: e.model.into(),
            turn: e.turn.into(),
            sub: e.sub,
            tokens: e.value.tokens,
        });
        Ok(())
    })
    .unwrap();
    (summarize(&tx, &s, &prices).unwrap(), rows)
}

fn capture(rows: &[Value]) -> Fixture {
    let f = setup();
    append(&f.file("session.jsonl"), rows);
    let stats = f.capture();
    assert_eq!(stats["file_errors"], 0, "{stats}");
    f
}

#[test]
fn null_and_duplicate_counters_do_not_charge_cache_writes_twice() {
    let f = capture(&[
        meta("main"),
        turn("one", "gpt-5.5", 1),
        json!({"type":"event_msg","timestamp":"2026-04-29T10:00:00Z","payload":{"type":"token_count","info":null}}),
        count("2026-04-29T10:01:00Z", 80, 20, 10, 20),
        count("2026-04-29T10:02:00Z", 80, 20, 10, 20),
        count("2026-04-29T10:03:00Z", 120, 30, 15, 40),
    ]);
    let (usage, rows) = report(&f, "all");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].tokens, [80, 20, 10, 20, 0, 100]);
    assert_eq!(rows[1].tokens, [40, 10, 5, 20, 0, 60]);
    assert_eq!(usage.all.total.tokens, [120, 30, 15, 40, 0, 160]);
}

#[test]
fn changed_models_receive_only_their_own_deltas() {
    let f = capture(&[
        meta("main"),
        turn("one", "gpt-5.4", 1),
        token(100, 2),
        turn("two", "gpt-5.5", 3),
        token(175, 4),
    ]);
    let (usage, _) = report(&f, "all");
    assert_eq!(usage.all.models.len(), 2);
    assert_eq!(usage.all.models["gpt-5.4"].total.total(), 100);
    assert_eq!(usage.all.models["gpt-5.5"].total.total(), 75);
}

#[test]
fn side_chat_stays_on_the_root_across_task_boundaries() {
    let task = |kind, id| json!({"type":"event_msg","payload":{"type":kind,"turn_id":id}});
    let f = capture(&[
        meta("root-task"),
        turn("", "gpt-5.6-sol", 1),
        task("task_started", "main"),
        token(100, 2),
        task("task_complete", "main"),
        turn("", "gpt-5.6-terra", 3),
        task("task_started", "side"),
        token(160, 4),
        task("task_complete", "side"),
    ]);
    let (usage, rows) = report(&f, "all");
    assert_eq!(rows.len(), 2);
    for (r, model, id, n) in [
        (&rows[0], "gpt-5.6-sol", "main", 100),
        (&rows[1], "gpt-5.6-terra", "side", 60),
    ] {
        assert_eq!(r.task, "root-task");
        assert!(!r.sub);
        assert_eq!(r.model, model);
        assert_eq!(r.turn, id);
        assert_eq!(r.tokens[5], n);
    }
    assert_eq!(usage.all.total.total(), 160);
}

fn fork() -> Value {
    let mut row = session("fork", "/repo/fork");
    row["payload"]["forked_from_id"] = json!("parent");
    row
}

#[test]
fn imported_parent_is_only_a_baseline_for_the_returning_fork() {
    let mut parent = session("parent", "/repo/parent");
    parent["payload"]["git"] = json!({"repository_url":"https://example.invalid/parent.git"});
    let f = capture(&[
        fork(),
        turn("a", "gpt-5.5", 1),
        parent,
        turn("b", "gpt-5.5", 2),
        token(1000, 3),
        token(2000, 4),
        fork(),
        turn("c", "gpt-5.5", 5),
        token(2100, 6),
        token(2300, 7),
    ]);
    let (usage, rows) = report(&f, "all");
    assert_eq!(
        rows.iter().map(|r| r.tokens[5]).collect::<Vec<_>>(),
        [100, 200]
    );
    for row in rows {
        assert_eq!(row.task, "fork");
        assert_eq!(row.project, "/repo/fork");
        assert!(!row.sub);
    }
    assert_eq!(usage.all.total.total(), 300);
}

#[test]
fn fork_without_inline_parent_skips_first_counter() {
    let f = capture(&[
        fork(),
        turn("a", "gpt-5.5", 1),
        token(2000, 2),
        token(2300, 3),
    ]);
    let (_, rows) = report(&f, "all");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].task, "fork");
    assert_eq!(rows[0].tokens[5], 300);
}

#[test]
fn structured_fork_starts_charging_at_communication_boundary() {
    let mut sub = fork();
    sub["payload"]["source"] = json!({"subagent":{"thread_spawn":{"parent_thread_id":"parent"}}});
    let f = capture(&[
        sub,
        token(1000, 1),
        token(1200, 2),
        turn("own", "gpt-5.6-terra", 3),
        json!({"type":"inter_agent_communication_metadata","payload":{}}),
        token(1250, 4),
        token(1300, 5),
    ]);
    let (usage, rows) = report(&f, "all");
    assert_eq!(rows.len(), 2);
    for row in rows {
        assert_eq!(row.tokens[5], 50);
        assert_eq!(row.model, "gpt-5.6-terra");
        assert!(row.sub);
    }
    assert_eq!(usage.all.total.total(), 100);
}

#[test]
fn utc_midnight_splits_hours_and_days() {
    let f = capture(&[
        meta("main"),
        turn("a", "gpt-5.5", 1),
        count("2026-04-28T23:55:00Z", 100, 0, 0, 0),
        count("2026-04-29T00:05:00Z", 150, 0, 0, 0),
    ]);
    let (usage, _) = report(&f, "all");
    assert_eq!(usage.days.len(), 2);
    for ((date, day), (expected, hour, total)) in usage
        .days
        .iter()
        .zip([("2026-04-28", 23, 100), ("2026-04-29", 0, 50)])
    {
        assert_eq!(date.to_string(), expected);
        assert_eq!(day.total.total(), total);
        assert_eq!(day.hours.len(), 1);
        assert_eq!(day.hours[&hour].total(), total);
    }
}

#[test]
fn month_filters_after_computing_the_cross_month_delta() {
    let f = capture(&[
        meta("main"),
        turn("a", "gpt-5.5", 1),
        count("2026-03-31T23:00:00Z", 100, 0, 0, 0),
        count("2026-04-01T00:00:00Z", 150, 0, 0, 0),
    ]);
    let (_, rows) = report(&f, "month");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].tokens[5], 50);
}

#[test]
fn known_model_cost_and_credits_reach_group_and_overall_totals() {
    let f = capture(&[
        meta("main"),
        turn("one", "gpt-5.3-codex", 1),
        count("2026-04-29T10:00:00Z", 1_000_000, 250_000, 0, 100_000),
    ]);
    let (usage, _) = report(&f, "all");
    for t in [&usage.all.total, &usage.all.models["gpt-5.3-codex"].total] {
        assert_eq!(t.usd, 2.75625);
        assert_eq!(t.credits, 68.90625);
        assert_eq!((t.unpriced(), t.unknown_credits), (0, 0));
    }
    let model = json!(usage.all.models["gpt-5.3-codex"].total);
    assert_eq!(model["usd"], 2.75625);
    assert_eq!(model["credits"], 68.90625);
}

#[test]
fn ultra_uses_model_rates_with_separate_write_cost() {
    let mut context = turn("one", "gpt-5.6-sol", 1);
    context["payload"]["effort"] = json!("ultra");
    let f = capture(&[
        meta("main"),
        context,
        count("2026-07-09T10:00:00Z", 1_000_000, 250_000, 200_000, 100_000),
    ]);
    let (usage, rows) = report(&f, "all");
    assert_eq!(rows[0].model, "gpt-5.6-sol");
    assert_eq!(rows[0].tokens[2], 200_000);
    assert_eq!(
        f.scalar::<String>("select effort from ledger_contexts"),
        "ultra"
    );
    assert_eq!(usage.models()[0].0, "gpt-5.6-sol");
    let t = usage.all.total;
    assert_eq!((t.usd_parts[0], t.usd_parts[2]), (5.5, 2.5));
    assert_eq!((t.usd, t.credits), (12.75, 171.875));
    assert_eq!((t.unpriced(), t.unknown_credits), (0, 0));
}

#[test]
fn long_context_threshold_uses_each_response_not_running_input() {
    let f = capture(&[
        meta("main"),
        turn("one", "gpt-5.6-sol", 1),
        count("2026-07-09T10:00:00Z", 200_000, 50_000, 0, 20_000),
        count("2026-07-09T10:01:00Z", 400_000, 100_000, 0, 40_000),
    ]);
    let (usage, rows) = report(&f, "all");
    assert_eq!(
        rows.iter().map(|r| r.tokens[0]).collect::<Vec<_>>(),
        [200_000, 200_000]
    );
    let t = usage.all.total;
    assert_eq!(t.tokens[0], 400_000);
    assert_eq!(t.usd_parts, [1.5, 0.05, 0., 1.2]);
    assert_eq!((t.usd, t.credits), (2.75, 68.75));
    assert_eq!(usage.agents["main"].total.usd, 2.75);
}

#[test]
fn astra_pricing_starts_at_utc_midnight() {
    let f = setup();
    for (id, stamp) in [
        ("before", "2026-09-03T23:59:59Z"),
        ("after", "2026-09-04T00:00:00Z"),
    ] {
        append(
            &f.file(&format!("{id}.jsonl")),
            &[
                meta(id),
                turn("t", "gpt-6-astra", 1),
                count(stamp, 1_000_000, 0, 0, 100_000),
            ],
        );
    }
    assert_eq!(f.capture()["files_parsed"], 2);
    let (usage, _) = report(&f, "all");
    assert_eq!(usage.agents["before"].total.unpriced(), 1_100_000);
    assert_eq!(usage.agents["after"].total.unpriced(), 0);
    let model = &usage.all.models["gpt-6-astra"].total;
    let t = &usage.all.total;
    assert_eq!((t.usd, t.credits), (27.5, 375.));
    assert_eq!((t.unpriced(), t.unknown_credits), (1_100_000, 1_100_000));
    assert_eq!(json!(model), json!(t));
}

#[test]
fn unpriced_model_keeps_its_group_and_both_unknown_amounts() {
    let f = capture(&[
        meta("main"),
        turn("one", "gpt-5.6-pro", 1),
        count("2026-07-09T10:00:00Z", 1000, 100, 0, 50),
    ]);
    let (usage, _) = report(&f, "all");
    for t in [&usage.all.total, &usage.all.models["gpt-5.6-pro"].total] {
        assert_eq!(t.total(), 1050);
        assert_eq!((t.usd, t.credits), (0., 0.));
        assert_eq!((t.unpriced(), t.unknown_credits), (1050, 1050));
    }
}
