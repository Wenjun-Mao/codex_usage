#[path = "allowance_replacement_fixture.rs"]
pub mod fixture;
use anyhow::Result;
use fixture::*;
use serde_json::Value;

// $200 for each 20 percentage points, in a closed window. The current
// sample may borrow this reference but never its cost or observation span.
fn with_prior(current: impl Into<Vec<Reading>>, events: &[(f64, i64)]) -> Case {
    let mut c = case(current);
    let mut prior = vec![];
    for i in 0..5 {
        let h = -24. + 5. * i as f64;
        prior.push(point(h, 10. + 20. * i as f64).deadline(-2.));
        if i > 0 {
            c.costs.push((h, 200));
        }
    }
    prior.append(&mut c.live);
    c.live = prior;
    c.costs.extend_from_slice(events);
    c
}

fn flat(hours: &[f64]) -> Vec<Reading> {
    hours.iter().map(|&h| point(h, 20.)).collect()
}

// Keep the same costs and any extra task evidence, but make the anchor
// the only live read, including when the reference comes from a prior window.
fn histories(c: &Case) -> Result<[Output; 2]> {
    let (anchor, history) = c.live.split_last().unwrap();
    let mut mixed = case([*anchor]);
    mixed.tasks.extend_from_slice(history);
    mixed.tasks.extend_from_slice(&c.tasks);
    mixed.costs.clone_from(&c.costs);
    mixed.unpriced.clone_from(&c.unpriced);
    Ok([c.run()?, mixed.run()?])
}

#[test]
fn flat_meter_uses_priced_flow_even_on_partial_spans() -> Result<()> {
    let c = with_prior(flat(&[0., 0.25, 0.5]), &[(0., 999), (0.25, 2), (0.5, 3)]);
    for out in histories(&c)? {
        for row in out.rates() {
            assert_eq!(row["rate"], 1.);
            assert_eq!(row["cost"], 5.);
            assert_eq!(row["span_seconds"], 1800.);
            assert_eq!(row["exhaustion"], seconds(80.5) as f64);
            assert_eq!(row["reset_balance"], -87.5);
            assert_eq!(row["method"], "calibrated cost");
            assert_eq!(row["reference"]["value"], 1000.);
        }
        assert_eq!(out.rates()[1]["observations"], 3);
        assert_eq!(out.html.matches("(estimated):").count(), 3);
        assert_eq!(out.html.matches("Estimated to run out").count(), 3);
    }
    Ok(())
}

#[test]
fn three_horizons_share_one_reference_not_one_span() -> Result<()> {
    let c = with_prior(
        flat(&[0., 12., 24., 47., 47.5, 48.]),
        &[(12., 10), (24., 10), (47., 20), (47.5, 1), (48., 1)],
    );
    for out in histories(&c)? {
        let reference = out.rates()[0].get("reference").unwrap();
        assert_eq!(reference["value"], 1000.);
        for (row, (cost, span, rate)) in out.rates().iter().zip([
            (2., 3600., 0.2),
            (22., 86400., 22. / 240.),
            (42., 172800., 42. / 480.),
        ]) {
            assert_eq!(row["cost"], cost);
            assert_eq!(row["span_seconds"], span);
            assert!((row["rate"].as_f64().unwrap() - rate).abs() < 1e-12);
            assert_eq!(row.get("reference"), Some(reference));
        }
    }
    Ok(())
}

#[test]
fn resets_clip_preceding_and_boundary_costs() -> Result<()> {
    let first = point(0., 99.);
    for new in [
        Reading {
            credits: Some(2),
            ..first
        },
        first.deadline(192.),
        Reading {
            plan: "plus",
            ..first
        },
    ] {
        let mut c = with_prior(
            [
                point(-1., 100.),
                new,
                Reading { hour: 0.5, ..new },
                Reading { hour: 1., ..new },
            ],
            &[(-0.5, 999), (0., 999), (0.5, 2), (1., 3)],
        );
        for p in &mut c.live[..5] {
            p.plan = new.plan;
        }
        for out in histories(&c)? {
            for r in out.rates() {
                assert_eq!(r["cost"], 5.);
                assert_eq!(r["rate"], 0.5);
                assert_eq!(r["span_seconds"], 3600.);
            }
        }
    }
    Ok(())
}

#[test]
fn full_cutoff_survives_correction_and_conflict_but_not_a_supported_reset() -> Result<()> {
    let mut c = with_prior(
        [
            point(0., 95.),
            point(0.5, 100.),
            point(1., 99.),
            point(1.5, 99.5),
        ],
        &[(1.5, 1000)],
    );
    for conflict in [false, true] {
        if conflict {
            c.live.insert(6, point(0.5, 99.));
        }
        for out in histories(&c)? {
            for row in out.rates() {
                assert_eq!(row["method"], "direct meter");
                assert_eq!(row["calibrated_reason"], "reported-full cost cutoff");
            }
        }
    }
    let new = Reading {
        credits: Some(2),
        ..point(0., 99.)
    };
    let c = with_prior(
        [
            point(-1., 98.),
            point(-0.5, 99.),
            point(-0.5, 100.),
            new,
            Reading { hour: 0.5, ..new },
            Reading { hour: 1., ..new },
        ],
        &[(0., 1000), (0.5, 2), (1., 3)],
    );
    for out in histories(&c)? {
        for row in out.rates() {
            assert_eq!(row["rate"], 0.5);
            assert_eq!(row["cost"], 5.);
        }
    }
    Ok(())
}

#[test]
fn unpriced_period_falls_back_to_signed_daily_meter() -> Result<()> {
    let mut c = with_prior(
        [
            point(0., 10.),
            point(1., 13.),
            point(2., 12.),
            point(3., 13.),
            point(4., 14.),
        ],
        &[(4., 1)],
    );
    c.unpriced.push((4., 1));
    for out in histories(&c)? {
        let daily = &out.rates()[1];
        assert_eq!(daily["method"], "direct meter");
        assert_eq!(daily["rate"], 1.);
        assert_eq!(daily["calibrated_reason"], "unpriced period usage");
    }
    Ok(())
}

#[test]
fn zero_flow_preserves_a_fractional_remaining_balance() -> Result<()> {
    let c = with_prior([point(0., 99.8), point(1., 99.8)], &[]);
    for out in histories(&c)? {
        for r in out.rates() {
            assert_eq!(r["rate"], 0.);
            assert_eq!(r.get("exhaustion"), Some(&Value::Null));
        }
        assert_eq!(
            out.html
                .matches("less than 1% would remain at reset")
                .count(),
            3
        );
        assert!(!out.html.contains("About 0%"));
    }
    Ok(())
}

#[test]
fn current_fit_replaces_prior_but_future_observations_cannot() -> Result<()> {
    let previous = with_prior(flat(&[0., 0.5, 1.]), &[(1., 50)]);
    let mut c = with_prior(
        [
            point(0., 20.),
            point(0.25, 22.),
            point(0.5, 25.),
            point(0.75, 28.),
            point(1., 30.),
        ],
        &[(0.25, 10), (0.5, 15), (0.75, 15), (1., 10), (2., 999)],
    );
    let current = histories(&c)?;
    c.tasks.push(point(2., 50.));
    let future = histories(&c)?;
    for ((previous, current), future) in histories(&previous)?.iter().zip(&current).zip(&future) {
        assert_ne!(future.report["windows"], current.report["windows"]);
        assert_eq!(future.rates(), current.rates());
        for (prev, row) in previous.rates().iter().zip(current.rates()) {
            assert_eq!(prev["reference"]["previous"], true);
            assert_eq!(row["reference"]["previous"], false);
            assert_eq!(row["reference"]["value"], 500.);
            assert_eq!(row["rate"], 2. * prev["rate"].as_f64().unwrap());
        }
    }
    Ok(())
}

#[test]
fn references_are_specific_to_limit_and_duration_not_slot() -> Result<()> {
    let mut c = with_prior(flat(&[0., 0.5, 1.]), &[(1., 10)]);
    // For each $40, bill 4, 8 or 20 points against the three buckets.
    for (_, cost) in &mut c.costs[..4] {
        *cost = 40;
    }
    for i in 0..5 {
        c.live[i].used = 10. + 4. * i as f64;
        let mut other = c.live[i];
        other.limit = "other";
        other.used = 5. + 8. * i as f64;
        c.tasks.push(other);
        let mut short = c.live[i];
        short.minutes = 300;
        short.used = 5. + 20. * i as f64;
        c.tasks.push(short);
    }
    for (limit, minutes, slot, value) in [
        ("codex", 10080, "primary", 1000.),
        ("codex", 300, "primary", 200.),
        ("other", 10080, "primary", 500.),
        ("codex", 10080, "secondary", 1000.),
    ] {
        for p in &mut c.live[5..] {
            p.limit = limit;
            p.minutes = minutes;
            p.slot = slot;
        }
        assert_eq!(c.run()?.rates()[0]["reference"]["value"], value);
    }
    Ok(())
}

#[test]
fn absent_live_plan_uses_only_uncontested_limit_wide_identity() -> Result<()> {
    let missing = |hour| Reading {
        plan: "",
        ..point(hour, 20.)
    };
    let mut c = with_prior(
        [
            point(0., 20.),
            point(0.5, 20.),
            missing(1.),
            missing(1.5),
            missing(2.),
        ],
        &[(1., 1000), (1.5, 2), (2., 3)],
    );
    // Fit a recent Plus window and a distinct, older Pro window.
    for p in &mut c.live[..5] {
        p.plan = "plus";
    }
    for i in 0..5 {
        let h = -48. + 4. * i as f64;
        c.tasks.push(point(h, 10. + 20. * i as f64).deadline(-28.));
        if i > 0 {
            c.costs.push((h, 20));
        }
    }
    let other = Reading {
        minutes: 300,
        plan: "plus",
        ..point(0.75, 20.)
    };
    c.tasks.push(other);
    for out in histories(&c)? {
        assert_eq!(out.report["windows"][0]["estimate"]["value"], 100.);
        for row in out.rates() {
            assert_eq!(row["reference"]["plan"], "plus");
            assert_eq!(row["rate"], 0.5);
        }
    }
    c.tasks.extend([
        Reading { hour: 2., ..other },
        Reading {
            hour: 2.,
            plan: "pro",
            ..other
        },
    ]);
    let blank = c.live.pop().unwrap();
    c.live.push(point(2., 20.));
    for out in histories(&c)? {
        for row in out.rates() {
            assert_eq!(row.get("reference"), Some(&Value::Null));
        }
    }
    // Retain the original blank observation alongside the named live anchor.
    c.live.insert(c.live.len() - 1, blank);
    c.costs.retain(|&(hour, _)| hour < 0.);
    c.costs.push((2., 5));
    for conflicted in histories(&c)? {
        check_conflicting_anchor(&conflicted);
    }
    Ok(())
}

fn check_conflicting_anchor(conflicted: &Output) {
    let anchor = &conflicted.report["status"]["active_buckets"][0];
    assert_eq!(anchor["timestamp"], at(2.).to_rfc3339());
    assert_eq!(anchor["plan"], "pro");
    assert_eq!(anchor["duration_minutes"], 10080);
    assert_eq!(conflicted.report["windows"][0]["estimate"]["value"], 100.);
    let mut tied: Vec<_> = conflicted
        .raw
        .iter()
        .filter(|r| r["timestamp"] == anchor["timestamp"])
        .map(|r| {
            (
                r["duration_minutes"].as_i64().unwrap(),
                r["plan"].as_str().unwrap(),
            )
        })
        .collect();
    tied.sort_unstable();
    assert_eq!(
        tied,
        [(300, "plus"), (300, "pro"), (10080, ""), (10080, "pro")]
    );
    for row in conflicted.rates() {
        assert_eq!(row.get("reference"), Some(&Value::Null));
    }
}
