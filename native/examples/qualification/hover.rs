//! Real issued detail links, including the repeated local hour in Toronto.
use crate::breakdown::{base, follow};
use crate::ledger::{Event, Ledger, event};
use anyhow::{Result, ensure};
use chrono::{DateTime, Duration, Utc};
use rusqlite::params;
use serde_json::{Value, json};

pub fn cases() -> Result<Value> {
    let mut views = vec![];
    for scenario in ["single-day", "multi-day", "dst", "tokens"] {
        let daily = scenario == "multi-day";
        let (start, periods) = match scenario {
            "dst" => ("2026-11-01T04:00:00Z", 25),
            "multi-day" => ("2026-10-10T04:00:00Z", 7),
            _ => ("2026-10-10T04:00:00Z", 24),
        };
        let start = start.parse::<DateTime<Utc>>()?;
        let step = if daily {
            Duration::days(1)
        } else {
            Duration::hours(1)
        };
        let stamps: Vec<_> = (0..periods)
            .map(|i| (start + step * i).to_rfc3339())
            .collect();
        let mut rows = vec![];
        let tokens = scenario == "tokens";
        for stamp in &stamps {
            for (model, n) in [
                ("gpt-6.1-sol", if tokens { 139_030_000 } else { 18_549_446 }),
                ("gpt-6-astra", if tokens { 278_050_000 } else { 890_708 }),
                ("gpt-6-luna", 1),
            ] {
                rows.push(Event {
                    stamp,
                    ..event(model, n)
                });
            }
        }
        let mut db = Ledger::new(&rows, |db| {
            for (id, at) in [(1, start + step / 2), (2, start + step * 2 + step / 2)] {
                let key = format!("m{id}");
                db.execute(
                    "insert into quota_reads values(?,null,?,'pro',null,'')",
                    params![id, at.to_rfc3339()],
                )?;
                db.execute("insert into quota_observations values(?1,?2,?2,1,'codex','primary','pro',10,10080,?3,null,null)",
                    params![key,at.to_rfc3339(),start.timestamp()+604800])?;
                db.execute(
                    "insert into quota_provenance values(?,?,'live')",
                    params![key, format!("read:{id}")],
                )?;
            }
            Ok(())
        })?;
        db.zone = "America/Toronto";
        db.now = start + step * periods - Duration::seconds(1);
        let query = base(if daily { "all" } else { "today" });
        let mut page = db.report(&query)?;
        if tokens {
            page = follow(&mut db, &page, query, |s| s["metric"] == "tokens")?;
        }
        let html = page["html"].as_str().unwrap();
        let buckets = html.matches("class=\"ub-hover-target\"").count();
        ensure!(
            buckets == periods as usize,
            "{scenario}: {buckets} rather than {periods} buckets"
        );
        let details: Vec<_> = stamps
            .iter()
            .map(|stamp| {
                if daily {
                    format!("day:{}", &stamp[..10])
                } else {
                    format!("hour:{stamp}")
                }
            })
            .collect();
        views.push(json!({"scenario":scenario,"html":html,"details":details,"actions":page["breakdown_navigation"]["actions"]}));
    }
    Ok(json!({"views":views}))
}
