//! Real reset periods and diagnostic fragments across the Toronto clock fold.
use crate::account::{Case, Reading, case, point};
use crate::allowance::render;
use anyhow::{Context, Result};
use serde_json::{Value, json};

const START: f64 = 31. * 24. + 3.5;

fn p(hour: f64, used: f64, reset: f64) -> Reading {
    point(START + hour, used).deadline(START + reset)
}

fn history() -> Case {
    let mut c = case(
        (0..123)
            .map(|i| p(f64::from(i) / 60., 10. + f64::from(i) / 4., 8.))
            .collect::<Vec<_>>(),
    );
    c.live.extend([
        p(3., 45., 9.),
        p(4., 50., 9.),
        p(4., 55., 9.),
        p(5., 60., 9.),
        p(6., 5., 20.),
    ]);
    c.costs = c.live.iter().map(|p| (p.hour, 1)).collect();
    c
}

fn dense() -> Case {
    let mut c = case(vec![]);
    for i in 0..41 {
        let h = 2. * f64::from(i);
        c.live.extend([p(h, 5., h + 2.), p(h + 1., 80., h + 2.)]);
    }
    c.tasks = (0..80)
        .map(|i| Reading {
            limit: "other",
            minutes: 300,
            credits: None,
            reset: None,
            ..p(f64::from(i) / 60., if i % 2 == 0 { 80. } else { 10. }, 8.)
        })
        .collect();
    c
}

fn conflicts() -> Case {
    let mut c = case([p(0., 40., 120.), p(2., 50., 120.), p(4., 60., 120.)]);
    c.tasks = vec![
        p(1., 1., 120.),
        Reading {
            slot: "secondary",
            ..p(2., 99., 120.)
        },
        p(3., 55., 121.),
    ];
    c
}

fn economics() -> Case {
    let mut c = case([p(0., 80., 5.), p(0.9, 90., 5.)]);
    for (base, step, reset) in [(1., 0.4, 8.), (4., 0.2, 10.)] {
        for i in 0..6 {
            let i = f64::from(i);
            c.live.push(p(base + i * step, i * 10., reset));
        }
        c.tasks.push(p(base - 0.05, 0., reset));
    }
    c.costs = c.live.iter().map(|p| (p.hour, 5)).collect();
    c
}

pub fn append(views: &mut Vec<Value>) -> Result<()> {
    let unknown = |h, v| Reading {
        reset: None,
        ..p(h, v, 120.)
    };
    let mut lone = case([unknown(4., 60.)]);
    lone.tasks.push(unknown(0., 10.));
    let mut extra = vec![];
    for (variant, c) in [
        ("official-conflicts", conflicts()),
        (
            "uncertain-current",
            case([unknown(0., 80.), unknown(1., 10.), unknown(2., 15.)]),
        ),
        ("lone-current", lone),
        ("reset-economics", economics()),
    ] {
        let mut data = render(c, &[]).context(variant)?;
        data["variant"] = json!(variant);
        extra.push(data);
    }
    let mut page = render(
        history(),
        &[
            json!({"kind":"periods","index":1}),
            json!({"capture_page":1}),
            json!({"capture_order":"oldest"}),
            json!({"kind":"cross"}),
            json!({"kind":"periods","index":0}),
        ],
    )
    .context("period-history")?;
    page["scenario"] = json!("period-history");
    page["variants"] = json!(extra);
    views.push(page);
    let mut dense = render(
        dense(),
        &[
            json!({"period_page":1,"kind":""}),
            json!({"period_page":2,"kind":""}),
            json!({"period_page":3,"kind":""}),
            json!({"kind":"periods","index":40}),
            json!({"uncertain_page":1,"kind":""}),
            json!({"uncertain_page":2,"kind":""}),
            json!({"uncertain_page":3,"kind":""}),
            json!({"kind":"uncertain","index":39}),
        ],
    )
    .context("period-history-dense")?;
    dense["scenario"] = json!("period-history-dense");
    views.push(dense);
    Ok(())
}
