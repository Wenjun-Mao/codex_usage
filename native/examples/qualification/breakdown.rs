//! Synthetic account and calendar extremes, through the actual interactive renderer.
use crate::ledger::{Event, Ledger, event, range};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Duration, Timelike, Utc};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use usage_account::work;
use usage_query::Query;

pub fn base(kind: &str) -> Query {
    let mut q = range(kind);
    q.insert("theme".into(), vec!["day".into()]);
    q
}

fn balance(case: &str, index: i64) -> String {
    let ordinary = if index < 3 {
        100 - index * 10
    } else {
        70 - (index - 3) * 2
    };
    match case {
        "extreme-balances" if index > 0 => format!(
            "999999999999999999.{:018}",
            1_000_000_000_000_000_000_i64 - index
        ),
        "extreme-balances" => "1000000000000000000".into(),
        "tiny-balances" => format!("0.{:018}", 10 - index),
        "signed-credit-changes" => if index % 2 == 0 {
            "0"
        } else {
            "1000000000000000000"
        }
        .into(),
        "large-balance-small-decrease" => format!("{}.000000000000000001", 62400 + ordinary),
        _ => format!("{ordinary}.000000000000000001"),
    }
}

pub fn quota(db: &Connection, case: &str, now: DateTime<Utc>) -> Result<()> {
    let duration = match case {
        "five-hour-only" => Some(300),
        "missing-duration" => None,
        _ => Some(10080),
    };
    let extended = matches!(
        case,
        "main"
            | "partial-coverage"
            | "large-balance-small-decrease"
            | "extreme-balances"
            | "tiny-balances"
            | "signed-credit-changes"
    );
    for (i, used) in [90., 95., 100., 10., 14., 18., 22., 21., 30., 34., 40.]
        .into_iter()
        .enumerate()
    {
        let i = i as i64;
        if (i < 3 && !extended) || (i == 10 && case != "multi-weekly") {
            continue;
        }
        let at = if i < 3 {
            now - Duration::days(10 - i)
        } else {
            now - Duration::hours((9 - i).max(0) * 12)
        };
        let reset = now + Duration::days(if i < 3 { -4 } else { 4 });
        let (plan, limit) = if i == 10 {
            ("plus", "another-limit")
        } else {
            ("pro", "codex")
        };
        let slot = if i > 3 && i % 2 == 0 && i < 10 {
            "secondary"
        } else {
            "primary"
        };
        let key = format!("capture:{i}");
        db.execute(
            "insert into quota_reads values(?,null,?,?,null,'')",
            params![i + 1, at.to_rfc3339(), plan],
        )?;
        db.execute(
            "insert into quota_observations values(?1,?2,?2,1,?3,?4,?5,?6,?7,?8,null,null)",
            params![
                key,
                at.to_rfc3339(),
                limit,
                slot,
                plan,
                used,
                duration,
                reset.timestamp()
            ],
        )?;
        db.execute(
            "insert into quota_provenance values(?,?,'live')",
            params![key, format!("read:{}", i + 1)],
        )?;
        db.execute(
            "insert into credit_observations values(?,?,1,?,?)",
            params![
                i + 1,
                extended.then(|| balance(case, i)),
                case == "unlimited-balances",
                if !extended && case != "unlimited-balances" {
                    "missing"
                } else {
                    ""
                }
            ],
        )?;
    }
    if case == "partial-coverage" {
        db.execute("update ledger_sources set is_stale=1", [])?;
    }
    Ok(())
}

fn fixture(case: &str, now: DateTime<Utc>, zone: &'static str, days: i64) -> Result<Ledger> {
    let projects: Vec<_> = (0..13).map(|p| format!("project-{p:02}")).collect();
    let models = [
        "gpt-6.1-sol",
        "gpt-6-luna",
        "codex-auto-review",
        "unknown-synthetic",
    ];
    let stamps: Vec<_> = (0..days)
        .rev()
        .flat_map(|day| {
            [1, 6, 11].into_iter().flat_map(move |hour| {
                (1..=4).map(move |minute| {
                    (now - Duration::days(day))
                        .with_hour(hour)
                        .unwrap()
                        .with_minute(minute)
                        .unwrap()
                        .to_rfc3339()
                })
            })
        })
        .collect();
    let mut rows = vec![];
    let scale = if case == "large-token-scale" { 1000 } else { 1 };
    for (p, project) in projects.iter().enumerate() {
        for (i, stamp) in stamps.iter().enumerate() {
            let n = (13 - p as i64) * (i as i64 % 4 + 1) * 100 * scale;
            rows.push(Event {
                project,
                stamp,
                cached: n / 2,
                output: n,
                ..event(models[i % 4], n)
            });
        }
    }
    let mut db = Ledger::new(&rows, |db| quota(db, case, now))?;
    db.zone = zone;
    db.now = now;
    Ok(db)
}

pub fn follow(
    db: &mut Ledger,
    page: &Value,
    mut q: Query,
    pick: impl Fn(&Value) -> bool,
) -> Result<Value> {
    let action = page["breakdown_navigation"]["actions"]
        .as_array()
        .context("actions")?
        .iter()
        .find(|a| pick(&a["state"]))
        .context("no issued action matches")?;
    q.insert("breakdown_action".into(), vec![action.to_string()]);
    let next = db.report(&q)?;
    ensure!(
        next["breakdown_navigation"]["state"] == action["state"],
        "ignored issued navigation"
    );
    Ok(next)
}

fn view(label: &str, page: &Value) -> Value {
    json!({"scenario":label, "html":page["html"], "state":page["breakdown_navigation"]["state"]})
}

fn warm(page: &Value, work_count: &mut u64) -> Result<()> {
    let counts = work::take();
    *work_count += counts.history_loads + counts.pace_fits + counts.price_scans;
    ensure!(
        page["cache_hit"] == true && counts == work::Work::default(),
        "unexpected navigation work: {counts:?}"
    );
    Ok(())
}

fn main_cases(now: DateTime<Utc>, work_count: &mut u64) -> Result<Vec<Value>> {
    let mut db = fixture("main", now, "UTC", 12)?;
    work::take();
    let mut page = db.report(&base("all"))?;
    let cold = work::take();
    ensure!(
        cold.history_loads > 0 && cold.pace_fits > 0 && cold.price_scans > 0,
        "empty work counters: {cold:?}"
    );
    let repeat = db.report(&base("all"))?;
    warm(&repeat, work_count)?;
    ensure!(page["html"] == repeat["html"], "unsteady warm report");
    let mut cases = vec![view("daily-cost-model", &page)];
    for (key, value) in [
        ("metric", "tokens"),
        ("group", "project"),
        ("metric", "credits"),
        ("overlay", "balance"),
        ("overlay", "none"),
        ("grain", "hourly"),
        ("overlay", "weekly"),
        ("metric", "cost"),
        ("group", "model"),
        ("view", "project"),
        ("metric", "tokens"),
        ("metric", "credits"),
        ("view", "time"),
        ("grain", "daily"),
    ] {
        let mut state = page["breakdown_navigation"]["state"].clone();
        state[key] = json!(value);
        if key == "grain" {
            state["detail"] = json!("");
        }
        page = follow(&mut db, &page, base("all"), |s| s == &state)
            .with_context(|| format!("{state}"))?;
        warm(&page, work_count)?;
        cases.push(view(
            &format!("control-{key}-{value}-{}", cases.len()),
            &page,
        ));
    }
    for label in [
        "daily-drill",
        "previous",
        "hour-drill",
        "project-drill",
        "return-daily",
    ] {
        let mut daily = page["breakdown_navigation"]["state"].clone();
        daily["grain"] = json!("daily");
        daily["detail"] = json!("");
        page = follow(&mut db, &page, base("all"), |s| match label {
            "daily-drill" => s["detail"] == "day:2026-10-08",
            "previous" => s["day"].as_str() < daily["day"].as_str() && s["detail"] == "",
            "hour-drill" => s["detail"].as_str().unwrap().starts_with("hour:"),
            "project-drill" => s["project"] != "",
            _ => s == &daily,
        })
        .context(label)?;
        warm(&page, work_count)?;
        cases.push(view(label, &page));
    }
    for (label, empty, kind) in [
        ("empty-filter", true, "all"),
        ("month-selected", false, "month"),
        ("month-empty-filter", true, "month"),
    ] {
        let mut q = base(kind);
        if empty {
            q.insert("project_key".into(), vec!["nonexistent-synthetic".into()]);
        }
        let report = db.report(&q)?;
        if kind == "month" {
            ensure!(report["breakdown_navigation"]["state"]["day"] == "2026-10-09");
        }
        cases.push(view(label, &report));
    }
    db.now += Duration::hours(2);
    cases.push(view("expired-anchor", &db.report(&base("all"))?));
    Ok(cases)
}

pub fn cases() -> Result<Value> {
    let now = "2026-10-09T12:00:00Z".parse::<DateTime<Utc>>()?;
    let mut measured = 0;
    let mut reports = main_cases(now, &mut measured)?;
    for (label, days) in [
        ("partial-coverage", 12),
        ("thirty-days", 30),
        ("lord-howe-partial", 30),
        ("dense-history", 180),
        ("chatham-partial", 30),
        ("toronto-repeated", 4),
        ("five-hour-only", 4),
        ("missing-duration", 4),
        ("multi-weekly", 4),
        ("large-balance-small-decrease", 12),
        ("extreme-balances", 12),
        ("tiny-balances", 12),
        ("signed-credit-changes", 12),
        ("large-token-scale", 12),
        ("unknown-balances", 4),
        ("unlimited-balances", 4),
    ] {
        let (zone, adjust, drill) = match label {
            "lord-howe-partial" => ("Australia/Lord_Howe", -4, Some("2026-10-04")),
            "chatham-partial" => ("Pacific/Chatham", 0, Some("2026-09-27")),
            "toronto-repeated" => ("America/Toronto", 24, Some("2026-11-01")),
            _ => ("UTC", 0, None),
        };
        let mut ledger = fixture(label, now + Duration::days(adjust), zone, days)?;
        let mut page = ledger.report(&base("all")).context(label)?;
        if let Some(day) = drill {
            page = follow(&mut ledger, &page, base("all"), |s| {
                s["detail"] == format!("day:{day}")
            })
            .context(label)?;
        }
        if label == "large-token-scale" {
            page = follow(&mut ledger, &page, base("all"), |s| s["metric"] == "tokens")?;
        }
        let balance = label.contains("balance");
        if balance || label == "signed-credit-changes" {
            page = follow(&mut ledger, &page, base("all"), |s| {
                s["overlay"] == "balance"
            })?;
        }
        if balance
            || matches!(
                label,
                "missing-duration" | "five-hour-only" | "multi-weekly"
            )
        {
            let day = page["breakdown_navigation"]["state"]["day"]
                .as_str()
                .unwrap();
            page = follow(&mut ledger, &page, base("all"), |s| {
                s["detail"] == format!("readings:{day}")
            })
            .context(label)?;
        }
        reports.push(view(label, &page));
    }
    Ok(
        json!({"views":reports,"performance":{"warm_history_materializations_fits_reprices":measured}}),
    )
}
