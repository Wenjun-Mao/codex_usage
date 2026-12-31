//! Status cases enter through the ledger with real timestamps and credit evidence.
use crate::account::{Case, Reading, at, case, point};
use crate::breakdown::base;
use crate::periods;
use anyhow::{Context, Result, ensure};
use chrono::Duration;
use serde_json::{Value, json};
use usage_dashboard::Dashboard;

fn example(scenario: &str) -> Case {
    let mut steps = vec![
        (0., 0.),
        (8., 4.),
        (16., 8.),
        (24., 12.),
        (31., 15.),
        (31.5, 17.),
        (32., 20.),
    ];
    if scenario == "insufficient" {
        steps = vec![(31., 15.), (31.5, 17.), (32., 20.)];
    }
    if scenario == "previous-window" {
        steps = vec![(31., 0.), (31.5, 2.), (32., 5.)];
    }
    let mut c = case(
        steps
            .iter()
            .map(|&(t, v)| point(t, v).deadline(120.))
            .collect::<Vec<_>>(),
    );
    c.costs = steps.iter().map(|&(t, v)| (t, v as i64)).collect();
    for i in (1..c.costs.len()).rev() {
        c.costs[i].1 -= c.costs[i - 1].1;
    }
    c.costs.iter_mut().for_each(|(_, n)| *n *= 10);
    if scenario == "previous-window" {
        for i in (0..5).rev() {
            let t = -24. + 5. * i as f64;
            c.live
                .insert(0, point(t, 10. + 20. * i as f64).deadline(-2.));
            if i > 0 {
                c.costs.insert(0, (t, 252));
            }
        }
    }
    if scenario == "unavailable" {
        c.tasks = std::mem::take(&mut c.live);
        return c;
    }
    let last = c.live.len() - 1;
    if scenario == "stale" {
        c.age = 3601;
    }
    if scenario == "partial" {
        c.live[last].partial = true;
    }
    if scenario == "multi-bucket" {
        c.extra_buckets.push(Reading {
            limit: "review",
            minutes: 300,
            slot: "secondary",
            ..point(32., 64.).deadline(34.)
        });
    }
    if !matches!(
        scenario,
        "credits-missing" | "credits-stale" | "credits-unlimited"
    ) {
        c.live[last - 1].balance = Some("40755.995");
    }
    match scenario {
        "credits-unlimited" => c.live[last].unlimited = true,
        "credits-missing" => (),
        "credits-stale" => c.live[last - 1].balance = Some("40630.745"),
        _ => c.live[last].balance = Some("40630.745"),
    }
    c
}

pub fn render(c: Case, actions: &[Value]) -> Result<Value> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("private/test.db");
    let mut db = usage_ledger::open_writer(&path)?;
    let tx = db.transaction()?;
    c.seed(&tx)?;
    usage_ledger::advance(&tx)?;
    tx.commit()?;
    drop(db);
    let last = c
        .live
        .last()
        .or(c.tasks.last())
        .context("no readings")?
        .hour;
    let now = at(last) + Duration::seconds(c.age);
    let mut dashboard = Dashboard::default();
    let mut run = |action: Option<&Value>| -> Result<Value> {
        let mut q = base("all");
        if let Some(action) = action {
            q.insert("allowance_action".into(), vec![action.to_string()]);
        }
        let page = dashboard.report(&path, &json!({"timezone":"America/Toronto"}), &q, now)?;
        if let Some(action) = action {
            ensure!(
                page["allowance_navigation"]["state"] == action["state"],
                "ignored {action}"
            );
        }
        Ok(json!({"html":page["html"],"nav":page["allowance_navigation"]}))
    };
    let mut first = run(None)?;
    let mut steps = vec![];
    let mut nav = first["nav"].clone();
    for filter in actions {
        let issue = nav["actions"]
            .as_array()
            .context("actions")?
            .iter()
            .find(|a| {
                filter
                    .as_object()
                    .unwrap()
                    .iter()
                    .all(|(k, v)| &a["state"][k] == v)
            })
            .with_context(|| format!("no matching action: {filter} from {}", nav["state"]))?;
        let mut next = run(Some(issue))?;
        next["issued"] = issue.clone();
        nav = next["nav"].clone();
        steps.push(next);
    }
    first["steps"] = json!(steps);
    Ok(first)
}

pub fn cases() -> Result<Value> {
    let mut views = vec![];
    for scenario in [
        "qualified",
        "previous-window",
        "stale",
        "partial",
        "insufficient",
        "unavailable",
        "credits-stale",
        "credits-missing",
        "credits-unlimited",
        "multi-bucket",
    ] {
        let links = if scenario == "qualified" {
            vec![json!({"kind":"periods","index":0})]
        } else {
            vec![]
        };
        let mut page = render(example(scenario), &links).context(scenario)?;
        page["scenario"] = json!(scenario);
        views.push(page);
    }
    for used in [0, 17, 83, 100] {
        let mut page = render(case([point(32., f64::from(used))]), &[])?;
        page["scenario"] = json!("meter");
        page["used"] = json!(used);
        views.push(page);
    }
    periods::append(&mut views)?;
    Ok(json!({"views":views}))
}
