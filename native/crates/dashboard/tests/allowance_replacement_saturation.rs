#[path = "allowance_replacement_fixture.rs"]
pub mod fixture;
use anyhow::Result;
use fixture::*;
use serde_json::{Value, json};

fn readings(used: &[f64]) -> Vec<Reading> {
    used.iter()
        .enumerate()
        .map(|(i, &v)| point(i as f64 / 4., v))
        .collect()
}

fn priced(used: &[f64], costs: &[i64]) -> Case {
    assert_eq!(used.len(), costs.len());
    let mut c = case(readings(used));
    c.costs = costs
        .iter()
        .enumerate()
        .map(|(i, &v)| (i as f64 / 4., v))
        .collect();
    c
}

#[test]
fn first_full_freezes_the_fit_through_a_small_correction() -> Result<()> {
    let mut c = priced(
        &[0., 25., 50., 75., 99., 100., 100., 99., 100.],
        &[0, 375, 375, 375, 360, 115, 200, 200, 200],
    );
    // The latest reading crosses midnight, but the fitted data does not.
    c.timezone = "America/Noronha";
    let out = c.run()?;
    assert_eq!(out.report["headline"]["fit_end"], at(1.).to_rfc3339());
    assert_eq!(out.report["headline"]["end"], at(2.).to_rfc3339());
    assert!(
        out.html.contains("<p>Observed 2026-09-30 ·")
            || out.html.contains("<p>Observed 2026-09-30</p>")
    );
    let e = &out.report["windows"][0]["estimate"];
    assert_eq!(out.page["sizes"], json!([9]));
    assert_eq!(e["value"], 1500.);
    assert_eq!(e["span"], 99);
    assert_eq!(e["bins"], 5);
    assert_eq!(e["cost_span"], 1485.);
    Ok(())
}

#[test]
fn unpriced_tail_is_not_part_of_either_fit() -> Result<()> {
    let mut c = priced(
        &[
            0., 25., 50., 75., 99., 100., 100., 99., 3., 23., 43., 63., 83.,
        ],
        &[0, 375, 375, 375, 360, 500, 500, 500, 0, 200, 200, 200, 200],
    );
    c.unpriced = vec![(1.25, 100), (1.5, 100), (1.75, 100)];
    let out = c.run()?;
    let w = &out.report["windows"];
    assert_eq!(out.page["sizes"], json!([8, 5]));
    assert_eq!(w[0]["estimate"]["value"], 1500.);
    assert_eq!(w[0]["fully_priced"], true);
    assert_eq!(w[0]["excluded_observations"], 3);
    assert_eq!(w[0]["fit_end"], at(1.).to_rfc3339());
    assert_eq!(w[1]["estimate"]["value"], 1000.);
    assert_eq!(w[1]["excluded_observations"], 0);
    assert_eq!(out.periods()[0]["unpriced_tokens"], 300);
    serde_json::to_string(&out.report)?;
    Ok(())
}

#[test]
fn full_meters_are_ineligible_but_fractional_near_full_still_fits() -> Result<()> {
    let full = priced(&[100.; 5], &[0, 1, 1, 1, 1]).run()?;
    assert_eq!(
        full.report["windows"][0]["estimate"].get("value"),
        Some(&Value::Null)
    );
    let near = priced(&[80., 85., 90., 95., 99.9], &[0, 50, 50, 50, 50]).run()?;
    assert_eq!(near.report["windows"][0]["estimate"]["value"], 1000.);
    Ok(())
}

#[test]
fn simultaneous_full_always_cuts_the_fit_in_both_orders() -> Result<()> {
    for first in [false, true] {
        let mut c = priced(
            &[0., 25., 50., 75., 99., 99., 99.],
            &[0, 375, 375, 375, 360, 1015, 1000],
        );
        c.live.insert(if first { 4 } else { 5 }, point(1., 100.));
        let out = c.run()?;
        assert_eq!(
            out.raw.iter().filter(|r| r["used_percent"] == 100.).count(),
            1
        );
        assert_eq!(out.page["sizes"], json!([7]));
        let w = &out.report["windows"][0];
        assert_eq!(w["reported_full_at"], at(1.).to_rfc3339());
        assert_eq!(w["estimate"].get("value"), Some(&Value::Null));
        assert_eq!(w["estimate"]["bins"], 4);
        assert_eq!(w["excluded_observations"], 3);
        assert!(
            out.page["reset_history"]["uncertain"]
                .as_array()
                .unwrap()
                .iter()
                .any(|u| u["capture_indices"]["size"] == 2)
        );
    }
    Ok(())
}

#[test]
fn full_cannot_be_followed_by_a_qualifying_fit_in_the_same_reset_period() -> Result<()> {
    let out = priced(&[100., 10., 20., 30., 40., 50.], &[0, 0, 1, 1, 1, 1]).run()?;
    assert_eq!(out.report["windows"][1]["estimate"]["value"], 10.);
    assert_eq!(out.periods().len(), 1);
    assert_eq!(out.periods()[0].get("allowance_value"), Some(&Value::Null));
    Ok(())
}

#[test]
fn total_usage_keeps_the_post_full_tail_and_missing_prices() -> Result<()> {
    let mut c = priced(&[0., 50., 100., 100.], &[10, 20, 30, 40]);
    c.unpriced = vec![(0.75, 7)];
    c.complete = false;
    let out = c.run()?;
    let p = &out.periods()[0];
    assert_eq!(p["usage_usd"], 100.);
    assert_eq!(p["allowance_used"], 100.);
    assert_eq!(p["unpriced_tokens"], 7);
    assert_eq!(p["coverage_complete"], false);
    assert_eq!(p.get("allowance_value"), Some(&Value::Null));
    Ok(())
}
