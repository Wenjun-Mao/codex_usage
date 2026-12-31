//! Dense weekly boundaries and credit readings from a real seven-day ledger.
use crate::breakdown::{base, follow};
use crate::ledger::{Event, Ledger, event};
use anyhow::{Result, ensure};
use chrono::{DateTime, Duration, Utc};
use rusqlite::{Connection, params};
use serde_json::{Value, json};

fn readings(db: &Connection, start: DateTime<Utc>, scenario: &str) -> Result<()> {
    let mut next = 0_i64;
    let mut insert = |at: DateTime<Utc>,
                      used: f64,
                      secondary: bool,
                      balance: Option<i64>|
     -> Result<()> {
        next += 1;
        let key = format!("dense:{next}");
        let (limit, plan) = if secondary {
            ("secondary", "plus")
        } else {
            ("codex", "pro")
        };
        db.execute(
            "insert into quota_reads values(?,null,?,?,null,'')",
            params![next, at.to_rfc3339(), plan],
        )?;
        if let Some(credits) = balance {
            db.execute(
                "insert into credit_observations values(?,?,1,0,'')",
                params![next, credits.to_string()],
            )?;
        } else {
            db.execute("insert into quota_observations values(?1,?2,?2,1,?3,'primary',?4,?5,10080,?6,null,null)",
                params![key,at.to_rfc3339(),limit,plan,used,at.timestamp()+604800])?;
            db.execute(
                "insert into quota_provenance values(?,?,'live')",
                params![key, format!("read:{next}")],
            )?;
        }
        Ok(())
    };
    if scenario.starts_with("weekly-") {
        return insert(
            start + Duration::hours(1),
            if scenario == "weekly-full" { 0. } else { 100. },
            false,
            None,
        );
    }
    for (part, (begin, length, used, increase)) in [
        (0., 3., 10., 40.),
        (3., 2.3, 0., 100.),
        (5.35, 0.15, 0., 8.),
    ]
    .into_iter()
    .enumerate()
    {
        for i in 0..4080 {
            let n = part as i64 * 4080 + i;
            let day = begin + length * i as f64 / 4080.;
            let at = start + Duration::microseconds((day * 86_400_000_000_f64).round() as i64);
            if scenario == "credit-balance" {
                if n % 1000 == 0 {
                    insert(at, 0., false, Some(62000 - n / 1000 * 100))?;
                }
            } else {
                insert(at, used + increase * (i as f64 / 4079.), false, None)?;
                if scenario == "multi-weekly" && matches!(n, 0 | 2000 | 4000) {
                    insert(at, 30., true, None)?;
                }
            }
        }
    }
    Ok(())
}

pub fn cases() -> Result<Value> {
    let start = "2026-10-04T00:00:00Z".parse::<DateTime<Utc>>()?;
    let stamps: Vec<_> = (0..7)
        .map(|day| (start + Duration::days(day)).to_rfc3339())
        .collect();
    let mut rows = vec![];
    for (stamp, n) in stamps.iter().zip([80_i64, 120, 185, 270, 550, 320, 0]) {
        rows.push(Event {
            stamp,
            ..event("gpt-6.1-sol", n * 100000)
        });
        rows.push(Event {
            stamp,
            ..event("gpt-6.3-astra", (n - 250).max(0) * 100000)
        });
    }
    let mut views = vec![];
    for (scenario, count) in [
        ("weekly-full", 1),
        ("weekly-empty", 1),
        ("credit-balance", 13),
        ("dense-weekly", 12240),
        ("multi-weekly", 12243),
    ] {
        let mut db = Ledger::new(&rows, |db| readings(db, start, scenario))?;
        db.now = start + Duration::days(6) + Duration::hours(5);
        let mut page = db.report(&base("all"))?;
        if scenario == "credit-balance" {
            page = follow(&mut db, &page, base("all"), |s| s["overlay"] == "balance")?;
        }
        let points = page["html"]
            .as_str()
            .unwrap()
            .matches("class=\"ub-account-point")
            .count();
        ensure!(
            points == count,
            "{scenario}: {points} instead of {count} captured marks"
        );
        views.push(json!({"scenario":scenario,"html":page["html"],"count":count}));
    }
    Ok(json!({"views":views}))
}
