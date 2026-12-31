//! One ledger across ingestion, timing repair, report reuse and quota-only updates.
#[path = "../crates/signals/tests/common/mod.rs"]
mod common;

use anyhow::Result;
use chrono::{DateTime, Utc};
use common::{Fixture, append, response};
use serde_json::json;
use usage_dashboard::Dashboard;
use usage_query::{Query, Selection, Totals, summarize};

fn amounts(t: &Totals, n: i64) {
    // 75 ordinary, 20 cache reads, 5 writes, 600 output (including 200 reasoning).
    // Oct 8 Sol schedule, expressed as integer nano-USD and nano-credits per response.
    assert_eq!(t.tokens, [100, 20, 5, 600, 200, 700].map(|x| x * n));
    assert_eq!(t.responses, n as u64);
    assert_eq!((t.excluded, t.unknown_usd, t.unknown_credits), (0, 0, 0));
    for (actual, components, expected) in [
        (t.usd, t.usd_parts, [150_000, 2_000, 12_500, 6_000_000]),
        (
            t.credits,
            t.credit_parts,
            [3_750_000, 50_000, 250_000, 150_000_000],
        ),
    ] {
        let scale = |x: f64| (x * 1e9).round() as i64;
        assert_eq!(components.map(scale), expected.map(|v| v * n));
        assert_eq!(scale(actual), expected.iter().sum::<i64>() * n);
    }
}

fn check(f: &Fixture, n: i64) -> Result<()> {
    let settings = json!({"timezone":"UTC"});
    let today = "2026-10-08T13:00:00Z".parse::<DateTime<Utc>>()?;
    let tx = f.db.unchecked_transaction()?;
    let prices = usage_account::price_book(&tx)?;
    for range in ["today", "all", "30d", "month"] {
        let query = Query::from([("range".into(), vec![range.into()])]);
        let selection = Selection::parse(&query, &settings, today)?;
        let report = summarize(&tx, &selection, &prices)?;
        amounts(&report.all.total, n);
        assert_eq!(report.projects.len(), 1);
        assert_eq!(report.days.len(), 1);
        let project = report.projects.values().next().unwrap();
        amounts(&project.total, n);
        amounts(&project.models["gpt-6.1-sol"].total, n);
        amounts(&project.roles[0], n);
        amounts(&project.roles[1], 0);
    }
    tx.commit()?;
    Ok(())
}

#[test]
fn timing_recovery_is_bounded_and_does_not_change_language_or_charges() -> Result<()> {
    let mut f = Fixture::new();
    let source = f.source("timed");
    for i in 0..20 {
        append(&source, &response(i));
    }
    f.language();
    let revision = f.revision();
    check(&f, 20)?;
    let work = f.recover();
    assert_eq!(work["sources"], 1);
    assert!(work["source_opens"].as_u64().unwrap() <= 4);
    assert!(work["source_bytes"].as_u64().unwrap() <= (16 << 20) + (640 << 10) + 1);
    assert_eq!(
        f.scalar::<i64>("SELECT COUNT(*) FROM ledger_speed_facts WHERE reason=''"),
        20
    );
    f.reopen();
    let warm = f.recover();
    assert_eq!(warm["source_opens"], 0);
    assert_eq!(warm["source_bytes"], 0);
    assert_eq!(f.revision(), revision);
    check(&f, 20)?;
    append(&source, &response(20));
    f.capture();
    check(&f, 21)?;
    assert_eq!(
        f.scalar::<i64>("SELECT COUNT(*) FROM ledger_speed_facts WHERE reason=''"),
        21
    );
    f.ensure_private();
    Ok(())
}

#[test]
fn quota_only_refresh_updates_the_meter_without_rebilling_any_response() -> Result<()> {
    let mut f = Fixture::new();
    let source = f.source("timed");
    for i in 0..20 {
        append(&source, &response(i));
    }
    f.capture();
    let mut dashboard = Dashboard::default();
    let mut page = || {
        dashboard.report(
            &f.home.join("ledger/db.sqlite3"),
            &json!({"timezone":"UTC"}),
            &Query::from([("range".into(), vec!["all".into()])]),
            "2026-10-08T13:00:00Z".parse()?,
        )
    };
    assert_eq!(page()?["cache_hit"], false);
    for (id, used) in [(1, 5), (2, 10)] {
        let stamp = format!("2026-10-08T12:5{id}:00+00:00");
        let key = format!("sample-{id}");
        let tx = f.db.transaction()?;
        tx.execute(
            "insert into quota_reads values(?,null,?,'pro',null,'')",
            (id, &stamp),
        )?;
        tx.execute(
            "insert into quota_observations values(?1,?2,?2,1,'codex','secondary',
            'pro',?3,10080,unixepoch('2026-10-15T12:00:00Z'),null,null)",
            (&key, &stamp, used),
        )?;
        tx.execute(
            "insert into quota_provenance values(?,?,'live')",
            (&key, format!("read:{id}")),
        )?;
        usage_ledger::advance(&tx)?;
        tx.commit()?;
        let first = page()?;
        let warm = page()?;
        assert_eq!(first["cache_hit"], false);
        assert_eq!(warm["cache_hit"], true);
        assert_eq!(first["html"], warm["html"]);
        let html = first["html"].as_str().unwrap();
        assert!(html.contains(&format!("{}% remaining", 100 - used)));
        assert!(html.contains("14,000") && html.contains("$0.12"));
        check(&f, 20)?;
    }
    Ok(())
}
