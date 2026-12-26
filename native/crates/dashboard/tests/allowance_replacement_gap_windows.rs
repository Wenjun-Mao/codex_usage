//! Observe the production segmentation and reference selectors directly. The
//! report intentionally omits member lists, and pace::fit rebuilds windows
//! before selection if the report includes any future observation.
#[path = "../../account/src/calendar.rs"]
pub mod calendar;
#[path = "../../account/src/continuity.rs"]
pub mod continuity;
#[path = "../../account/src/db.rs"]
pub mod db;
#[path = "allowance_replacement_fixture.rs"]
pub mod fixture;
#[path = "../../account/src/estimate.rs"]
pub mod gap_estimate;
#[path = "../../account/src/prices.rs"]
pub mod gap_prices;
#[path = "../../account/src/pace.rs"]
pub mod pace;
#[path = "../../account/src/series.rs"]
pub mod series;
#[path = "../../account/src/windows.rs"]
pub mod windows;

// Keep included unit-test names distinct from the account crate's tests.
use gap_estimate as estimate;
use gap_prices as prices;
use usage_account::RATES;

// Use the account crate's actual decoded points. Its quota module is private;
// only the series key alias and the two fixture constants are needed here.
mod quota {
    pub use usage_account::Point;
    pub type Key<'a> = (&'a str, Option<i64>);
    pub const LIVE: u8 = 1;
    pub const WEEK: i64 = 10080;
}

use anyhow::Result;
use fixture::{Reading, at, case, point};
use serde_json::{Value, json};

fn priced_prefix(connection: &rusqlite::Connection) -> Result<prices::Prefix> {
    let db = db::Db(connection);
    let mut scratch = prices::Scratch::default();
    prices::Prices::load(&db)?.fill(&db, &mut scratch)?;
    Ok(scratch.prefix)
}

fn sample(hour: f64, used: f64) -> Reading {
    Reading {
        minutes: 333,
        credits: None,
        ..point(hour, used).deadline(20.)
    }
}

// Each fixture has only distinct live readings, with no task filtering or
// duplicate merging. Compare the observed windows with the engine on the
// same snapshot and every member with the original, ordered input groups.
fn check_members(groups: &[&[Reading]]) -> Result<()> {
    let input = groups
        .iter()
        .flat_map(|g| g.iter().copied())
        .collect::<Vec<_>>();
    let c = case(input);
    c.visit(|account, _, connection| {
        let prefix = priced_prefix(connection)?;
        let points: Vec<_> = account.points(0., f64::INFINITY).collect();
        assert_eq!(points.len(), c.live.len());
        let mut seen = 0;
        let summaries = windows::included(&points, &prefix, true, |members| {
            let expected = groups[seen];
            assert_eq!(members.len(), expected.len());
            for (p, r) in members.iter().zip(expected) {
                assert_eq!(
                    p.exported(),
                    json!({"timestamp": at(r.hour).to_rfc3339(), "limit_id": r.limit,
                        "duration_minutes": r.minutes, "plan": r.plan, "slot": r.slot,
                        "used_percent": r.used, "resets_at": r.reset,
                        "reset_credits": r.credits, "provenance": "Live probe"})
                );
            }
            seen += 1;
        });
        assert_eq!(seen, groups.len());
        assert_eq!(account.report()["windows"], Value::Array(summaries));
        Ok(())
    })
}

#[test]
fn fractional_window_owns_each_subsecond_capture_in_order() -> Result<()> {
    let points = [(407, "pro"), (1029, ""), (2135, "pro")].map(|(ms, plan)| Reading {
        plan,
        minutes: 10080,
        ..sample(ms as f64 / 3.6e6, 35.)
    });
    check_members(&[&points])
}

#[test]
fn slot_migration_keeps_members_in_their_limit_and_duration() -> Result<()> {
    let moved = [
        sample(0., 10.),
        Reading {
            slot: "secondary",
            plan: "",
            ..sample(1., 20.)
        },
        sample(2., 30.),
    ];
    let short = [0., 1., 2.].map(|h| Reading {
        minutes: 300,
        plan: "",
        ..sample(h, 50. + h)
    });
    let other = [0., 1., 2.].map(|h| Reading {
        limit: "other",
        plan: "",
        ..sample(h, 60. + h)
    });
    check_members(&[&moved, &short, &other])
}

#[test]
fn plan_runs_keep_every_original_member_in_order() -> Result<()> {
    for plans in [
        ["pro", "", "pro", "", "pro"],
        ["", "", "pro", "", ""],
        ["", "", "", "", ""],
    ] {
        let points = [0, 1, 2, 3, 4].map(|i| Reading {
            plan: plans[i],
            ..sample(i as f64, 5. * i as f64)
        });
        check_members(&[&points])?;
    }
    Ok(())
}

fn reference(start: f64, end: f64, value: Option<f64>) -> Value {
    json!({"limit_id":"codex", "plan":"pro", "duration_minutes":10080,
        "start":at(start).to_rfc3339(), "end":at(end).to_rfc3339(), "fully_priced":true,
        "estimate":{"value":value, "confidence":"Low/provisional"}})
}

fn horizons(fit: &[Value]) -> &[Value] {
    assert_eq!(fit.len(), 1);
    let rows = fit[0].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    rows
}

#[test]
fn eligible_current_reference_beats_prior_and_not_yet_available_fit() -> Result<()> {
    let mut c = case([0., 0.5, 1.].map(|h| point(h, 20.)));
    c.costs.push((1., 10));
    check_reference(&c)?;
    c.tasks.extend(c.live.drain(..2));
    check_reference(&c)
}

fn check_reference(c: &fixture::Case) -> Result<()> {
    c.visit(|account, _, connection| {
        let points: Vec<_> = account.points(0., f64::INFINITY).collect();
        assert_eq!(points.len(), 3);
        for p in &points[..2] {
            assert_eq!(p.sources & quota::LIVE != 0, c.tasks.is_empty());
        }
        let anchor = points[2];
        assert_eq!(anchor.stamp, at(1.).to_rfc3339());
        assert_eq!(anchor.sources, quota::LIVE);
        assert_eq!(anchor.dur, Some(quota::WEEK));
        let anchors = std::slice::from_ref(anchor);
        let (cycles, _) = series::prepare(&points, anchors)?;
        let prefix = priced_prefix(connection)?;
        assert_eq!(prefix.0, [(anchor.t, 10., 0)]);

        let prior = reference(-24., -1., Some(1000.));
        let previous = [prior.clone(), reference(0., 1., None)];
        let competing = [
            prior,
            reference(0., 1., Some(500.)),
            reference(1., 2., Some(1.)),
        ];
        let plan = cycles[0].state.plan;
        let selected = windows::reference(&competing, anchor, plan)?;
        assert_eq!(selected["value"], 500.);
        assert_eq!(selected["previous"], false);
        let mut later = anchor.clone();
        later.t = fixture::seconds(2.) as f64;
        later.stamp = at(2.).to_rfc3339();
        assert_eq!(windows::reference(&competing, &later, plan)?["value"], 1.);

        // fit rebuilds from raw observations if given future windows. Pass
        // the causal candidates and require the same selection as above.
        let fit = |fits: &[Value]| pace::fit(anchors, &cycles, &points, &prefix, fits, true);
        let before = fit(&previous)?;
        let after = fit(&competing[..2])?;
        for ((old, new), name) in horizons(&before)
            .iter()
            .zip(horizons(&after))
            .zip(["Recent", "Daily", "Cycle"])
        {
            for row in [old, new] {
                assert_eq!(row["name"], name);
                assert_eq!(row["observations"], 3);
                assert_eq!(row["cost"], 10.);
                assert_eq!(row["span_seconds"], 3600.);
                assert_eq!(row["method"], "calibrated cost");
            }
            assert_eq!(old["reference"]["previous"], true);
            assert_eq!(old["reference"]["value"], 1000.);
            assert_eq!(old["rate"], 1.);
            assert_eq!(new["reference"], selected);
            assert_eq!(new["rate"], 2. * old["rate"].as_f64().unwrap());
        }
        Ok(())
    })
}
