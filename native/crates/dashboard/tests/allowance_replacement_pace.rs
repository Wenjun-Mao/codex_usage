#[path = "allowance_replacement_fixture.rs"]
pub mod fixture;
use anyhow::Result;
use fixture::*;
use serde_json::Value;

fn direct(points: &[(f64, f64)]) -> Result<Output> {
    case(points.iter().map(|&(h, v)| point(h, v)).collect::<Vec<_>>()).run()
}

// Replay the same series with only the final anchor coming from a live read.
fn histories(points: impl Into<Vec<Reading>>) -> [Case; 2] {
    let original = case(points);
    let (anchor, history) = original.live.split_last().unwrap();
    let mut mixed = case([*anchor]);
    mixed.tasks.extend_from_slice(history);
    [original, mixed]
}

fn cycles(points: &[(f64, f64)]) -> Result<[Output; 2]> {
    let [live, mixed] = histories(points.iter().map(|&(h, v)| point(h, v)).collect::<Vec<_>>());
    Ok([live.run()?, mixed.run()?])
}

#[test]
fn idle_time_and_capture_density_do_not_reweight_endpoints() -> Result<()> {
    let sparse = cycles(&[(0., 10.), (2., 10.), (4., 18.)])?;
    let dense = cycles(&[
        (0., 10.),
        (0.5, 10.),
        (1., 10.),
        (1.5, 10.),
        (2., 10.),
        (4., 18.),
    ])?;
    for out in sparse.iter().chain(&dense) {
        assert_eq!(out.rates()[2]["rate"], 2.);
        assert_eq!(out.rates()[2]["exhaustion"], seconds(45.) as f64);
    }
    Ok(())
}

#[test]
fn recent_and_daily_use_signed_elapsed_rates() -> Result<()> {
    let sparse = direct(&[(0., 10.), (0.5, 12.), (1., 20.)])?;
    let dense = direct(&[
        (0., 10.),
        (0.1, 10.),
        (0.2, 10.),
        (0.3, 10.),
        (0.5, 12.),
        (1., 20.),
    ])?;
    for out in [&sparse, &dense] {
        assert_eq!(out.rates()[0]["rate"], 10.);
    }
    let points = (0..=24)
        .map(|h| {
            point(
                h as f64,
                if h <= 21 {
                    5. + h as f64
                } else {
                    26. + 8. * (h - 21) as f64
                },
            )
        })
        .collect::<Vec<_>>();
    let out = case(points).run()?;
    assert_eq!(out.rates()[1]["rate"], 45. / 24.);
    assert_eq!(out.rates()[1]["span_seconds"], 86400.);
    let out = direct(&[(0., 10.), (1., 13.), (2., 12.), (3., 13.), (4., 14.)])?;
    assert_eq!(out.rates()[1]["rate"], 1.);
    let out = direct(&[(0., 10.), (3., 14.), (6., 18.), (9., 16.), (12., 12.)])?;
    assert_eq!(out.rates()[1]["rate"], 2. / 12.);
    Ok(())
}

#[test]
fn recent_signed_corrections_do_not_invent_movement() -> Result<()> {
    let mut p = [(0., 20.), (0.25, 23.), (0.5, 22.), (0.75, 23.), (1., 21.)];
    assert_eq!(direct(&p)?.rates()[0].get("rate"), Some(&Value::Null));
    p[4].1 = 24.;
    let out = direct(&p)?;
    assert_eq!(out.rates()[0]["rate"], 4.);
    assert_eq!(out.rates()[0]["corrections"], 1);
    Ok(())
}

#[test]
fn cycle_restarts_at_the_first_actual_observation() -> Result<()> {
    for (first, reason) in [
        (
            Reading {
                credits: Some(2),
                ..point(0., 31.)
            },
            "reset credit decrease",
        ),
        (
            Reading {
                reset: Some(seconds(168.) + 120),
                ..point(0., 31.)
            },
            "deadline rebase",
        ),
        (point(0., 5.), "unknown boundary"),
        (
            Reading {
                plan: "plus",
                ..point(0., 31.)
            },
            "plan change",
        ),
    ] {
        for c in histories([
            point(-4., 30.),
            point(-3., 32.),
            first,
            Reading {
                hour: 1.,
                used: first.used + 2.,
                ..first
            },
            Reading {
                hour: 2.,
                used: first.used + 4.,
                ..first
            },
        ]) {
            let out = c.run()?;
            let cycle = &out.rates()[2];
            assert_eq!(cycle["boundary"], reason);
            assert_eq!(cycle["observed_start"], at(0.).to_rfc3339());
            assert_eq!(cycle["rate"], 2.);
            assert_eq!(cycle["observations"], 3);
            assert_eq!(cycle["span_seconds"], 7200.);
        }
    }
    Ok(())
}

#[test]
fn remembered_deadline_survives_a_missing_capture_clock() -> Result<()> {
    for c in histories([
        point(0., 40.).deadline(1.),
        Reading {
            reset: None,
            credits: None,
            ..point(0.5, 40.)
        },
        point(1., 39.5),
        point(1.5, 40.5),
        point(2., 41.5),
    ]) {
        let out = c.run()?;
        let cycle = &out.rates()[2];
        assert_eq!(cycle["boundary"], "scheduled reset");
        assert_eq!(cycle["observations"], 3);
        assert_eq!(cycle["rate"], 2.);
        assert_eq!(cycle["observed_start"], at(1.).to_rfc3339());
    }
    Ok(())
}

#[test]
fn no_drop_reset_jitter_and_exact_live_jump() -> Result<()> {
    let out = case([
        point(0., 20.).deadline(0.5),
        Reading {
            reset: None,
            ..point(0.25, 21.)
        },
        point(0.5, 22.),
    ])
    .run()?;
    assert_eq!(out.rates()[0]["boundary"], "scheduled reset");
    assert_eq!(out.rates()[0].get("rate"), Some(&Value::Null));
    let mut c = case([
        point(0., 20.),
        Reading {
            reset: Some(seconds(168.) + 30),
            ..point(0.25, 21.)
        },
        point(0.5, 22.),
    ]);
    assert_eq!(c.run()?.rates()[0]["rate"], 4.);
    c.live.push(point(0.51, 24.));
    let out = c.run()?;
    assert_eq!(out.rates()[0]["rate"], 4. / 0.51);
    assert_eq!(out.rates()[0]["anchor"], seconds(0.51) as f64);
    Ok(())
}

#[test]
fn plan_changes_cut_only_the_same_limit_at_or_before_the_anchor() -> Result<()> {
    let mut c = case([point(0., 10.), point(0.5, 12.), point(1., 14.)]);
    let baseline = c.run()?;
    let changed = Reading {
        plan: "plus",
        minutes: 300,
        ..point(0.75, 15.)
    };
    c.tasks = vec![changed];
    let out = c.run()?;
    assert_eq!(out.rates()[0]["boundary"], "plan change");
    assert_eq!(out.rates()[0].get("rate"), Some(&Value::Null));
    for outside in [
        Reading {
            limit: "other",
            ..changed
        },
        Reading {
            hour: 2.,
            ..changed
        },
    ] {
        c.tasks = vec![outside];
        assert_eq!(c.run()?.rates(), baseline.rates());
    }
    Ok(())
}

#[test]
fn cycle_signed_gate_reasons_survive_calibration_fallback() -> Result<()> {
    for out in cycles(&[(0., 10.), (1., 13.), (2., 12.), (3., 16.)])? {
        assert_eq!(out.rates()[2]["rate"], 2.);
        assert_eq!(out.rates()[2]["corrections"], 1);
    }
    for (points, reason) in [
        (vec![(0., 10.), (0.5, 12.)], "too few observations"),
        (
            vec![(0., 10.), (0.1, 11.), (0.2, 12.)],
            "short observed span",
        ),
        (
            vec![(0., 10.), (1., 14.), (2., 11.)],
            "insufficient signed movement",
        ),
        (
            vec![(0., 12.), (1., 11.), (2., 10.)],
            "insufficient signed movement",
        ),
    ] {
        for out in cycles(&points)? {
            let cycle = &out.rates()[2];
            assert_eq!(cycle.get("rate"), Some(&Value::Null));
            assert_eq!(
                cycle["reason"],
                format!("no compatible priced reference; direct meter: {reason}")
            );
        }
    }
    Ok(())
}

#[test]
fn conflict_cuts_older_points_but_rejects_a_disputed_live_anchor() -> Result<()> {
    let anchor = point(1., 24.);
    let new = [point(0., 22.), point(0.5, 23.), anchor];
    let old = [point(-2., 20.), point(-1., 21.), point(-1., 22.)];
    for c in histories([old, new].concat()) {
        let out = c.run()?;
        let cycle = &out.rates()[2];
        assert_eq!(cycle["boundary"], "observation conflict");
        assert_eq!(cycle["rate"], 2.);
        assert_eq!(cycle["conflicts"], 1);
        assert_eq!(cycle["observations"], 3);
    }
    for conflicting in [
        Reading {
            used: 25.,
            ..anchor
        },
        Reading {
            credits: Some(2),
            ..anchor
        },
        Reading {
            plan: "plus",
            ..anchor
        },
        Reading {
            reset: Some(seconds(168.) + 120),
            ..anchor
        },
    ] {
        for mut c in histories(new) {
            c.tasks.push(conflicting);
            let out = c.run()?;
            for row in out.rates() {
                assert_eq!(row.get("rate"), Some(&Value::Null));
                assert_eq!(
                    row["reason"],
                    "live anchor conflict; direct meter: live anchor conflict"
                );
            }
        }
    }
    let mut c = case([
        point(-1., 80.),
        point(-0.5, 81.),
        point(0., 5.),
        point(0.5, 7.),
        point(1., 9.),
    ]);
    assert_eq!(c.run()?.rates()[0]["rate"], 4.);
    c.live.insert(2, point(-0.5, 82.));
    assert_eq!(c.run()?.rates()[0]["rate"], 4.);
    Ok(())
}

#[test]
fn strong_boundaries_override_an_apparent_small_correction() -> Result<()> {
    let first = point(0., 30.);
    let missing = Reading {
        reset: None,
        credits: None,
        ..point(0.25, 30.)
    };
    let last = point(0.5, 29.5);
    for (a, b, why) in [
        (first.deadline(0.5), last, "scheduled reset"),
        (
            first,
            Reading {
                credits: Some(2),
                ..last
            },
            "reset credit decrease",
        ),
        (
            Reading {
                reset: Some(seconds(168.) + 120),
                ..first
            },
            last,
            "deadline rebase",
        ),
    ] {
        for c in histories([a, missing, b]) {
            let out = c.run()?;
            assert_eq!(out.report["windows"][0]["corrections"], 1);
            let recent = &out.rates()[0];
            assert_eq!(recent["observations"], 1);
            assert_eq!(recent["observed_start"], at(b.hour).to_rfc3339());
            assert_eq!(recent["boundary"], why);
            assert_eq!(recent.get("rate"), Some(&Value::Null));
        }
    }
    Ok(())
}

#[test]
fn recent_and_cycle_expire_against_capture_time_not_render_time() -> Result<()> {
    let clock = seconds(0.5);
    for c in histories([point(0., 95.), point(0.25, 97.), point(0.5, 99.)]) {
        check_expiry(c, clock)?;
    }
    // Keep exhaustion beyond the freshness boundary to isolate age alone.
    let mut later = case([point(0., 90.), point(0.25, 92.), point(0.5, 94.)]);
    later.age = 1799;
    assert_eq!(later.run()?.html.matches("Estimated to run out").count(), 2);
    later.age = 1800;
    let expired = later.run()?;
    assert_eq!(
        expired
            .html
            .matches("Forecast awaiting fresh capture")
            .count(),
        3
    );
    assert_eq!(expired.rates()[0]["exhaustion"], (clock + 2700) as f64);
    Ok(())
}

fn check_expiry(mut c: Case, clock: i64) -> Result<()> {
    for (age, partial, status, message) in [
        (0, true, "partial", "Estimated to run out"),
        (449, false, "fresh", "Estimated to run out"),
        (450, false, "fresh", "Forecast awaiting fresh capture"),
        (1800, false, "fresh", "Forecast awaiting fresh capture"),
        (3601, false, "stale", "Forecast awaiting fresh capture"),
    ] {
        c.age = age;
        c.live.last_mut().unwrap().partial = partial;
        let out = c.run()?;
        assert_eq!(out.report["status"]["probe_status"], status);
        for (i, name) in [(0, "Recent"), (2, "Cycle average")] {
            assert_eq!(out.rates()[i]["anchor"], clock as f64);
            assert_eq!(out.rates()[i]["exhaustion"], (clock + 450) as f64);
            assert!(
                out.html
                    .contains(&format!("{name} · 30m:</strong> {message}"))
            );
        }
    }
    c.age = 0;
    c.failed_probe = true;
    let stale = c.run()?;
    assert_eq!(stale.report["status"]["probe_status"], "stale");
    assert_eq!(stale.report["status"]["probe_age_seconds"], 0.);
    assert_eq!(
        stale
            .html
            .matches("Forecast awaiting fresh capture")
            .count(),
        3
    );
    c.failed_probe = false;
    for p in c.live.iter_mut().chain(&mut c.tasks) {
        p.reset = Some(clock);
    }
    assert_eq!(
        c.run()?
            .html
            .matches("Forecast awaiting fresh capture")
            .count(),
        3
    );
    for p in c.live.iter_mut().chain(&mut c.tasks) {
        p.reset = Some(seconds(168.));
    }
    c.live.last_mut().unwrap().used = 100.;
    assert_eq!(c.run()?.html.matches("Meter reports 100% used").count(), 3);
    Ok(())
}
