//! Multiple series spanning every named palette slot plus colliding unknown models.
use crate::breakdown::{base, follow};
use crate::speed::timed_ledger;
use anyhow::Result;
use chrono::{DateTime, Duration, Utc};
use serde_json::{Value, json};

pub fn cases() -> Result<Value> {
    let now = "2026-10-08T23:30:00Z".parse::<DateTime<Utc>>()?;
    let mut facts = vec![];
    for (index, model) in [
        "gpt-6-astra",
        "gpt-5.6-sol",
        "gpt-5.6-terra",
        "gpt-5.6-luna",
        "gpt-6-sol",
        "gpt-6-luna",
        "gpt-6.1-sol",
        "gpt-6.1-terra",
        "gpt-6.2-astra",
        "gpt-6.2-sol",
        "gpt-6.3-astra",
        "custom-one",
        "custom-two",
        "custom-three",
    ]
    .into_iter()
    .enumerate()
    {
        for day in (0..9).rev().filter(|day| *day != 4) {
            for i in 0..if day < 2 { 8 } else { 20 } {
                let stamp =
                    now - Duration::days(day) - Duration::hours(11) + Duration::seconds(30 * i);
                let rate = 5000. + 1000. * (index as f64 + (i % 3) as f64);
                facts.push((model, stamp.to_rfc3339(), rate));
            }
        }
    }
    let mut db = timed_ledger(now, &facts, true)?;
    let mut views = vec![];
    let mut append = |scenario: String, page: &Value| {
        views.push(json!({"scenario":scenario,"html":page["html"],
            "state":page["breakdown_navigation"]["state"],"widths":[1440,360]}));
    };
    let mut hourly = base("all");
    hourly.insert("speed_granularity".into(), vec!["hourly".into()]);
    append("all-hourly".into(), &db.report(&hourly)?);
    for (prefix, range) in [("all", "all"), ("range", "7d"), ("project-filter", "all")] {
        let mut q = base(range);
        if prefix == "project-filter" {
            q.insert("project_key".into(), vec!["demo".into()]);
        }
        let cost = db.report(&q)?;
        append(format!("{prefix}-cost"), &cost);
        let tokens = follow(&mut db, &cost, q.clone(), |s| s["metric"] == "tokens")?;
        append(format!("{prefix}-tokens"), &tokens);
        let stacks = follow(&mut db, &tokens, q, |s| s["view"] == "project")?;
        append(format!("{prefix}-stacks"), &stacks);
    }
    Ok(json!({"views":views}))
}
