//! Use retained speed facts, not precomputed display summaries.
use crate::breakdown::base;
use crate::ledger::{Event, Ledger, event};
use anyhow::{Result, ensure};
use chrono::{DateTime, Duration, Timelike, Utc};
use serde_json::{Value, json};
use usage_account::work;
use usage_query::Query;

pub fn fixture(converging: bool) -> Result<Ledger> {
    let now = "2026-10-08T23:30:00Z".parse::<DateTime<Utc>>()?;
    let mut facts = vec![];
    let mut batch = |model, day, hour, n: i64, rate: i64| {
        let stamp = (now - Duration::days(day)).with_hour(hour).unwrap();
        for i in 0..n {
            let at = stamp + Duration::seconds(30 * i);
            let speed = rate
                + match i * 4 / n {
                    0 => -8,
                    3 => 14,
                    _ => 0,
                };
            facts.push((model, at.to_rfc3339(), 600000.0 / (speed as f64)));
        }
    };
    if converging {
        for (model, samples) in [
            (
                "gpt-6.1-sol",
                &[
                    (0, 39),
                    (1, 37),
                    (7, 37),
                    (11, 31),
                    (12, 30),
                    (13, 42),
                    (14, 39),
                    (15, 37),
                    (16, 41),
                    (17, 39),
                    (18, 46),
                    (19, 61),
                    (20, 73),
                    (21, 74),
                ][..],
            ),
            ("gpt-6-astra", &[(19, 64), (20, 69), (21, 80)]),
            (
                "gpt-6-luna",
                &[
                    (0, 143),
                    (1, 143),
                    (7, 130),
                    (11, 122),
                    (14, 132),
                    (15, 142),
                    (16, 146),
                    (19, 153),
                    (20, 151),
                    (21, 148),
                ],
            ),
        ] {
            for &(hour, rate) in samples {
                batch(
                    model,
                    0,
                    hour,
                    if matches!(hour, 1 | 11 | 16) { 8 } else { 36 },
                    rate,
                );
            }
        }
    } else {
        for (model, rate) in [
            ("gpt-6-astra", 33),
            ("gpt-6.1-sol", 50),
            ("gpt-6-luna", 120),
        ] {
            for day in (0..=8).rev().filter(|d| *d != 4) {
                batch(model, day, 12, if day < 2 { 8 } else { 20 }, rate + day);
            }
        }
    }
    timed_ledger(now, &facts, false)
}

pub fn timed_ledger(
    now: DateTime<Utc>,
    facts: &[(&str, String, f64)],
    split: bool,
) -> Result<Ledger> {
    let mut rows: Vec<_> = facts
        .iter()
        .map(|(model, stamp, _)| Event {
            stamp,
            output: 600,
            ..event(model, 0)
        })
        .collect();
    if split {
        // Include events outside the selected project without perturbing its timing series.
        rows.push(Event {
            project: "other",
            stamp: &facts[0].1,
            ..event("external-only", 1000)
        });
    }
    let mut db = Ledger::new(&rows, |db| {
        let mut insert = db.prepare(
            "insert into ledger_speed_facts
            select generation_id,source_record_index,'response'||event_id,timestamp_us,
            json_object('usage',json_array(0,0,0,600,0,600),'min_item_ms',10,'metric_version',1,
            'start_ms',0,'end_ms',?1),'sig','' from ledger_usage_events where event_id=?2",
        )?;
        for (index, (_, _, millis)) in facts.iter().enumerate() {
            ensure!(insert.execute(rusqlite::params![millis, (index + 1) as i64])? == 1);
        }
        db.execute("insert into ledger_speed_identities select response_id,generation_id,record_index,0 from ledger_speed_facts",[])?;
        Ok(())
    })?;
    db.now = now;
    Ok(db)
}

fn query(range: &str, mode: &str) -> Query {
    let mut q = base(range);
    q.insert("speed_granularity".into(), vec![mode.into()]);
    q
}

pub fn cases() -> Result<Value> {
    let mut db = fixture(false)?;
    let daily = query("30d", "daily");
    work::take();
    let first = db.report(&daily)?;
    let cold = work::take();
    ensure!(
        cold.history_loads > 0 && cold.price_scans > 0,
        "missing cold observations"
    );
    let warm = db.report(&daily)?;
    ensure!(warm["cache_hit"] == true && warm["html"] == first["html"]);
    let hourly = db.report(&query("30d", "hourly"))?;
    let counts = work::take();
    ensure!(
        counts == work::Work::default(),
        "cost work during navigation: {counts:?}"
    );
    let mut empty = query("30d", "hourly");
    empty.insert("speed_window_start".into(), vec!["2026-09-18".into()]);
    let mut views = vec![];
    for (scenario, page) in [
        ("daily", first),
        ("hourly", hourly),
        ("daily-all", db.report(&query("all", "daily"))?),
        ("empty-week", db.report(&empty)?),
        ("single-day", db.report(&query("today", "hourly"))?),
        ("daily-single", db.report(&query("today", "daily"))?),
        (
            "converging",
            fixture(true)?.report(&query("today", "hourly"))?,
        ),
    ] {
        views.push(json!({"scenario":scenario,"html":page["html"]}));
    }
    Ok(
        json!({"views":views,"performance":{"warm_monetary_materializations":counts.history_loads+counts.price_scans+counts.pace_fits}}),
    )
}
