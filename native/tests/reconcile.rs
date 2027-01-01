//! The expected deltas, project identities and calendar dates are specified
//! independently of capture, query, billing and export. Never use real sessions.
#[path = "../crates/ingest/tests/common/mod.rs"]
mod common;
use anyhow::Result;
use chrono::DateTime;
use common::{Fixture, append, meta, setup, turn};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use usage_dashboard::Dashboard;
use usage_query::{Query, Selection, export, summarize, visit};

const A: &str = "https://example.invalid/team/alpha";
const B: &str = "https://example.invalid/team/beta";
const MODEL: &str = "gpt-6.3-astra";
const NOW: &str = "2027-01-01T03:00:00Z";

type Counts = [i64; 6]; // input, read, write, output, reasoning, total
#[derive(Clone, Copy, Debug)]
struct Fact {
    at: &'static str,
    day: &'static str,
    task: &'static str,
    key: &'static str,
    model: &'static str,
    tokens: Counts,
}

const EVENTS: [Fact; 7] = [
    Fact {
        at: "2026-12-31T04:59:59.999999Z",
        day: "2026-12-30",
        task: "root-a",
        key: A,
        model: MODEL,
        tokens: [11000, 1000, 0, 101, 7, 11101],
    },
    Fact {
        at: "2026-12-31T05:00:00Z",
        day: "2026-12-31",
        task: "root-a",
        key: A,
        model: MODEL,
        tokens: [10000, 8000, 200, 600, 100, 10600],
    },
    Fact {
        at: "2026-12-31T15:23:00Z",
        day: "2026-12-31",
        task: "root-b",
        key: B,
        model: MODEL,
        tokens: [50000, 50000, 0, 0, 0, 50000],
    },
    Fact {
        at: "2027-01-01T01:00:00Z",
        day: "2026-12-31",
        task: "child",
        key: A,
        model: MODEL,
        tokens: [5000, 2000, 0, 500, 70, 5500],
    },
    Fact {
        at: "2027-01-01T01:45:00Z",
        day: "2026-12-31",
        task: "root-b",
        key: B,
        model: "fixture-unpriced",
        tokens: [2000, 0, 0, 50, 0, 2050],
    },
    Fact {
        at: "2027-01-01T02:50:18.300Z",
        day: "2026-12-31",
        task: "root-a",
        key: A,
        model: MODEL,
        tokens: [20000, 0, 0, 1000, 0, 21000],
    },
    Fact {
        at: "2027-01-01T05:00:00Z",
        day: "2027-01-01",
        task: "root-a",
        key: A,
        model: MODEL,
        tokens: [40000, 0, 0, 1, 0, 40001],
    },
];

fn tokens([input, read, write, out, reason, total]: Counts) -> Value {
    json!({"input_tokens":input,"cached_input_tokens":read,"cache_write_input_tokens":write,
        "output_tokens":out,"reasoning_output_tokens":reason,"total_tokens":total})
}
fn raw(event: Fact, cumulative: Counts) -> Value {
    json!({"timestamp":event.at,"type":"event_msg","payload":{"type":"token_count",
        "info":{"last_token_usage":tokens(event.tokens),"total_token_usage":tokens(cumulative)}}})
}

fn corpus() -> Fixture {
    let f = setup();
    for (task, cwd, repo) in [
        ("root-a", "work", A),
        ("root-b", "other", B),
        ("child", "unrelated", ""),
    ] {
        let mut m = meta(task);
        m["payload"]["cwd"] = json!(f.home.join(cwd));
        if task == "child" {
            m["payload"]["source"] =
                json!({"subagent":{"thread_spawn":{"parent_thread_id":"root-a"}}});
        } else {
            m["payload"]["git"] = json!({"repository_url":format!("{repo}.git"),"branch":"main"});
        }
        append(
            &f.file(&format!("{task}.jsonl")),
            &[m, turn(task, MODEL, 1)],
        );
    }
    let a = f.file("root-a.jsonl");
    let b = f.file("root-b.jsonl");
    let midnight = raw(EVENTS[1], [21000, 9000, 200, 701, 107, 21701]);
    append(&a, &[raw(EVENTS[0], EVENTS[0].tokens), midnight.clone()]);
    append(&b, &[raw(EVENTS[2], EVENTS[2].tokens)]);
    assert_eq!(f.capture()["file_errors"], 0);
    append(
        &a,
        &[
            midnight,
            raw(EVENTS[5], [41000, 9000, 200, 1701, 107, 42701]),
            raw(EVENTS[6], [81000, 9000, 200, 1702, 107, 82702]),
        ],
    );
    append(
        &b,
        &[
            turn("second", "fixture-unpriced", 3),
            raw(EVENTS[4], [52000, 50000, 0, 50, 0, 52050]),
        ],
    );
    append(&f.file("child.jsonl"), &[raw(EVENTS[3], EVENTS[3].tokens)]);
    for _ in 0..2 {
        let stats = f.capture();
        assert_eq!(stats["file_errors"], 0);
        assert_eq!(stats["pending_files"], 0);
    }
    f
}

fn micros(v: &str) -> i64 {
    DateTime::parse_from_rfc3339(v).unwrap().timestamp_micros()
}

fn check_ledger(f: &Fixture) -> Result<()> {
    let db = f.open();
    let mut stmt=db.prepare("select e.timestamp_us,e.task_id,e.parent_task_id,e.usage_role,p.project_key,m.model_key,
        e.input_tokens,e.cached_input_tokens,e.cache_write_input_tokens,e.output_tokens,e.reasoning_output_tokens,e.total_tokens
        from ledger_usage_events e join ledger_generations g using(generation_id)
        join ledger_contexts c using(context_id) join ledger_projects p using(project_id)
        join ledger_models m using(model_id) where g.status='trusted' order by timestamp_us")?;
    let mut rows = stmt.query([])?;
    for e in EVENTS {
        let r = rows.next()?.expect("missing trusted event");
        let child = e.task == "child";
        assert_eq!(
            r.get::<_, i64>(0)?,
            micros(e.at),
            "trusted event order at {}",
            e.at
        );
        for (i, want) in [
            e.task,
            if child { "root-a" } else { "" },
            if child { "subagent" } else { "root" },
            e.key,
            e.model,
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(r.get::<_, String>(i + 1)?, want, "trusted identity {e:?}");
        }
        for (i, n) in e.tokens.into_iter().enumerate() {
            assert_eq!(r.get::<_, i64>(6 + i)?, n, "trusted counters {e:?}");
        }
    }
    assert!(
        rows.next()?.is_none(),
        "a flat counter or replay was billed twice"
    );
    Ok(())
}

#[derive(Default, Debug, PartialEq)]
struct Sum {
    tokens: Counts,
    n: u64,
    usd_tenths: [i64; 4],
    credits: [i64; 4],
    unpriced: i64,
}

impl Sum {
    fn record(&mut self, e: Fact) {
        self.n += 1;
        for (bucket, n) in self.tokens.iter_mut().zip(e.tokens) {
            *bucket += n;
        }
        let [input, read, write, out, _, total] = e.tokens;
        if e.model != MODEL {
            self.unpriced += total;
            return;
        }
        // Integer units of $0.0000001 and one millionth of a credit.
        let regular = input - read - write;
        for (i, n) in [regular, read, write, out].into_iter().enumerate() {
            self.usd_tenths[i] += n * [80, 4, 100, 400][i];
            self.credits[i] += n * [200, 10, 200, 1000][i];
        }
    }
    fn check(&self, t: &usage_query::Totals) {
        assert_eq!(t.tokens, self.tokens, "selected counters");
        assert_eq!(t.responses, self.n);
        assert_eq!(t.unpriced(), self.unpriced, "tokens without API rates");
        for i in 0..4 {
            assert_eq!(
                (t.usd_parts[i] * 1e7).round() as i64,
                self.usd_tenths[i],
                "USD component {i}"
            );
            assert_eq!(
                (t.credit_parts[i] * 1e6).round() as i64,
                self.credits[i],
                "credit component {i}"
            );
        }
        assert_eq!(
            (t.usd * 1e7).round() as i64,
            self.usd_tenths.iter().sum::<i64>()
        );
        assert_eq!(
            (t.credits * 1e6).round() as i64,
            self.credits.iter().sum::<i64>()
        );
    }
}

fn reconcile(f: &Fixture, range: &str, filter: Option<&str>) -> Result<()> {
    let mut q = Query::from([("range".into(), vec![range.into()])]);
    if let Some(key) = filter {
        q.insert("project_key".into(), vec![key.into()]);
    }
    let s = Selection::parse(&q, &json!({"timezone":"America/Toronto"}), NOW.parse()?)?;
    let mut db = f.open();
    let tx = db.transaction()?;
    let prices = usage_account::price_book(&tx)?;
    let mut events = BTreeMap::new();
    let mut all = Sum::default();
    let mut projects = BTreeMap::new();
    let mut agents = BTreeMap::new();
    for e in EVENTS {
        if (range == "today" && e.day != "2026-12-31") || filter.is_some_and(|k| k != e.key) {
            continue;
        }
        events.insert(micros(e.at), e);
        all.record(e);
        let group = projects
            .entry(e.key)
            .or_insert_with(|| [Sum::default(), Sum::default()]);
        group[usize::from(e.task == "child")].record(e);
        agents
            .entry([e.day, e.task, e.key].map(str::to_owned))
            .or_insert_with(Sum::default)
            .record(e);
    }
    visit(&tx, &s, &prices, |event| {
        let expected = events
            .remove(&event.instant.timestamp_micros())
            .expect("unexpected or duplicate event");
        assert_eq!(
            (
                event.task,
                event.project.key.as_str(),
                event.model,
                event.sub
            ),
            (
                expected.task,
                expected.key,
                expected.model,
                expected.task == "child"
            ),
            "selected event identity"
        );
        let mut charge = Sum::default();
        charge.record(expected);
        charge.check(&event.value);
        Ok(())
    })?;
    assert!(events.is_empty(), "events omitted: {events:?}");
    let report = summarize(&tx, &s, &prices)?;
    all.check(&report.all.total);
    assert_eq!(projects.len(), report.projects.len());
    for (key, [roots, subs]) in projects {
        roots.check(&report.projects[key].roles[0]);
        subs.check(&report.projects[key].roles[1]);
    }
    let activity = export(&tx, &s)?;
    assert_eq!(activity["row_count"], agents.len());
    let mut reader = csv::Reader::from_reader(activity["csv"].as_str().unwrap().as_bytes());
    for row in reader.records() {
        let r = row?;
        let group = agents
            .remove(&[&r[0], &r[1], &r[5]].map(str::to_owned))
            .expect("unexpected activity group");
        let [input, read, _, output, reasoning, total] = group.tokens;
        assert_eq!(
            &r[3],
            if &r[1] == "child" { "Subagent" } else { "Root" },
            "agent-day CSV role"
        );
        assert_eq!(&r[4], if &r[5] == A { "root-a" } else { "root-b" });
        assert_eq!(&r[6], if &r[5] == A { "alpha" } else { "beta" });
        for (i, n) in [input, read, output, reasoning, total, group.n as i64]
            .into_iter()
            .enumerate()
        {
            assert_eq!(&r[7 + i], n.to_string(), "agent-day CSV column {i}");
        }
    }
    assert!(agents.is_empty(), "missing CSV rows");
    Ok(())
}

#[test]
fn raw_counters_reconcile_with_each_trusted_event_project_role_charge_and_csv_row() -> Result<()> {
    let f = corpus();
    check_ledger(&f)?;
    for range in ["all", "today"] {
        for filter in [None, Some(A), Some(B)] {
            reconcile(&f, range, filter)?;
        }
    }
    Ok(())
}

#[test]
fn raw_dashboard_reconciles_before_and_after_local_midnight_without_a_capture() -> Result<()> {
    let f = corpus();
    let q = Query::from([("range".into(), vec!["today".into()])]);
    let mut dashboard = Dashboard::default();
    let revision = f.revision();
    let settings = json!({"timezone":"America/Toronto"});
    for (when, total, count, amount) in [
        (NOW, "89,150", 5, "$0.31 known"),
        ("2027-01-01T04:59:59.999999Z", "89,150", 5, "$0.31 known"),
        ("2027-01-01T05:00:00Z", "40,001", 1, "$0.32"),
    ] {
        let response = dashboard.report(&f.path, &settings, &q, when.parse()?)?;
        let page = response["html"].as_str().unwrap();
        let kpis = page
            .split_once("class=\"kpis\"")
            .unwrap()
            .1
            .split_once("</section>")
            .unwrap()
            .0;
        for value in [total, amount] {
            assert!(
                kpis.contains(&format!(r#"class="kpi-value">{value}</strong>"#)),
                "visible headline {when}: {value}"
            );
        }
        assert!(kpis.contains(&format!("{count} usage events")));
        assert_eq!(response["ledger_revision"], revision);
        let breakdown = page
            .split_once(r#"data-report-section="project-breakdown""#)
            .unwrap()
            .1;
        for (unit, key) in [("cost", A), ("tokens", if count == 5 { B } else { A })] {
            let chart = if count == 1 {
                breakdown
            } else {
                breakdown
                    .split_once(&format!("data-comparison-metric=\"{unit}\""))
                    .expect("different rankings")
                    .1
            };
            let row = chart.split_once("data-project-key=\"").unwrap().1;
            assert!(row.starts_with(key), "first by {unit} on {when}");
        }
        if count == 5 {
            assert!(page.contains("2,050 tokens") && page.contains("$0.2884"));
        } else {
            assert!(!breakdown.contains(B));
        }
    }
    Ok(())
}
