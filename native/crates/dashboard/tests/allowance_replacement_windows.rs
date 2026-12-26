#[path = "allowance_replacement_fixture.rs"]
pub mod fixture;
use anyhow::Result;
use fixture::*;
use serde_json::{Value, json};

fn sample(hour: f64, used: f64) -> Reading {
    Reading {
        minutes: 333,
        credits: None,
        ..point(hour, used).deadline(20.)
    }
}

fn run(points: Vec<Reading>) -> Result<Output> {
    let mut c = case(points);
    let mut last = 0;
    for p in &c.live {
        let total = 321 + 12 * p.used.round_ties_even() as i64;
        if total > last {
            c.costs.push((p.hour, total - last));
        }
        last = total;
    }
    c.run()
}

fn line(values: &[f64]) -> Vec<Reading> {
    values
        .iter()
        .enumerate()
        .map(|(i, &v)| sample(i as f64, v))
        .collect()
}

#[test]
fn unsupported_drops_are_counted_once_without_splitting() -> Result<()> {
    for drop in [1., 2., 4.9] {
        let out = case(line(&[50., 50. - drop, 55.])).run()?;
        assert_eq!(out.page["sizes"], json!([3]));
        assert_eq!(out.report["windows"][0]["corrections"], 1);
    }
    Ok(())
}

#[test]
fn scheduled_reset_survives_slot_migration() -> Result<()> {
    let out = case([
        sample(0., 10.),
        Reading {
            slot: "secondary",
            ..sample(1., 60.)
        },
        sample(21., 2.).deadline(30.),
    ])
    .run()?;
    assert_eq!(out.page["sizes"], json!([2, 1]));
    let first = &out.report["windows"][0];
    assert_eq!(first["closure"], "scheduled-compatible");
    assert_eq!(first["completed"], true);
    Ok(())
}

#[test]
fn banked_and_simultaneous_resets_are_distinct() -> Result<()> {
    let mut pair = line(&[70., 2.]);
    pair[0].credits = Some(2);
    pair[1].credits = Some(1);
    assert_eq!(
        case(pair).run()?.report["windows"][0]["closure"],
        "banked-reset-compatible"
    );
    for other in [false, true] {
        let mut points = line(&[70., 2.]);
        points.extend(line(&[70., 2.]).into_iter().map(|mut p| {
            if other {
                p.limit = "other";
            } else {
                p.minutes = 300;
                p.slot = "secondary";
            }
            p
        }));
        let out = case(points).run()?;
        assert_eq!(
            out.report["windows"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|w| w["closure"] == "global-reset-compatible")
                .count(),
            2
        );
    }
    Ok(())
}

#[test]
fn ten_percent_is_inclusive_with_five_bins() -> Result<()> {
    for (span, values) in [(9, [0., 2., 5., 7., 9.]), (10, [0., 2., 5., 8., 10.])] {
        let out = run(line(&values))?;
        let e = &out.report["windows"][0]["estimate"];
        assert_eq!(e["span"], span);
        assert_eq!(e["bins"], 5);
        if span == 9 {
            assert_eq!(e.get("value"), Some(&Value::Null));
        } else {
            assert_eq!(e["confidence"], "Low/provisional");
            assert_eq!(e["value"], 1200.);
        }
    }
    Ok(())
}

#[test]
fn two_resets_do_not_share_a_slope() -> Result<()> {
    let mut c = case(line(&[
        0., 10., 20., 30., 40., 50., 0., 10., 20., 30., 40., 50.,
    ]));
    c.costs = (1..12)
        .map(|i| (i as f64, if i == 6 { 999 } else { 30 }))
        .collect();
    let out = c.run()?;
    assert_eq!(out.page["sizes"], json!([6, 6]));
    for w in out.report["windows"].as_array().unwrap() {
        assert_eq!(w["estimate"]["value"], 300.);
    }
    Ok(())
}

#[test]
fn returning_plan_cannot_reopen_the_previous_window() -> Result<()> {
    let out = case([
        sample(0., 10.),
        Reading {
            plan: "plus",
            ..sample(1., 20.)
        },
        sample(2., 30.),
    ])
    .run()?;
    assert_eq!(out.page["sizes"], json!([1, 1, 1]));
    let first = &out.report["windows"][0];
    assert_eq!(first["closure"], "identity-change");
    assert_eq!(first["completed"], false);
    Ok(())
}

#[test]
fn plan_runs_preserve_raw_metadata_and_isolate_unknown_segments() -> Result<()> {
    for (plans, expected, sizes) in [
        (["pro", "", "pro", "", "pro"], vec!["pro"], vec![5]),
        (["", "", "pro", "", ""], vec!["pro"], vec![5]),
        (["", "", "", "", ""], vec![""], vec![5]),
        (
            ["pro", "", "", "plus", ""],
            vec!["pro", "", "plus"],
            vec![1, 2, 2],
        ),
        (
            ["pro", "", "plus", "", "pro"],
            vec!["pro", "", "plus", "", "pro"],
            vec![1; 5],
        ),
    ] {
        let readings = plans
            .into_iter()
            .enumerate()
            .map(|(i, plan)| Reading {
                plan,
                ..sample(i as f64, 5. * i as f64)
            })
            .collect::<Vec<_>>();
        let out = case(readings.clone()).run()?;
        let windows = out.report["windows"].as_array().unwrap();
        assert_eq!(out.page["sizes"], json!(sizes));
        assert_eq!(windows.len(), expected.len());
        let mut start = 0;
        for ((w, plan), size) in windows.iter().zip(expected).zip(sizes) {
            assert_eq!(w["plan"], plan);
            assert_eq!(w["start"], out.raw[start]["timestamp"]);
            start += size;
            assert_eq!(w["end"], out.raw[start - 1]["timestamp"]);
            if start < 5 {
                assert_eq!(w["closure"], "identity-change");
            }
        }
        assert_eq!(out.raw.len(), 5);
        for (p, r) in readings.iter().zip(out.raw) {
            assert_eq!(
                r,
                json!({"timestamp":at(p.hour).to_rfc3339(),"plan":p.plan,"used_percent":p.used,
                "duration_minutes":333,"slot":"primary","limit_id":"codex","reset_credits":null,
                "resets_at":seconds(20.),"provenance":"Live probe"})
            );
        }
    }
    Ok(())
}

#[test]
fn missing_metadata_limits_confidence_even_with_a_resolved_plan() -> Result<()> {
    for missing in [false, true] {
        let mut points = (0..13)
            .map(|i| sample(i as f64, (5 * i) as f64))
            .collect::<Vec<_>>();
        for (i, p) in points.iter_mut().enumerate() {
            if missing || i == 3 {
                p.plan = "";
            }
        }
        let mut last = sample(21., 0.).deadline(30.);
        if missing {
            last.plan = "";
        }
        points.push(last);
        let out = run(points)?;
        let first = &out.report["windows"][0];
        assert_eq!(first["closure"], "scheduled-compatible");
        assert_eq!(first["plan"], if missing { "" } else { "pro" });
        assert_eq!(first["estimate"]["value"], 1200.);
        assert_eq!(first["estimate"]["confidence"], "Low/provisional");
    }
    Ok(())
}

#[test]
fn fractional_cadence_keeps_plan_and_each_capture() -> Result<()> {
    let mut readings = vec![];
    for (ms, plan) in [(407, "pro"), (1029, ""), (2135, "pro")] {
        readings.push(Reading {
            plan,
            minutes: 10080,
            ..sample(ms as f64 / 3.6e6, 35.)
        });
    }
    let out = case(readings.clone()).run()?;
    assert_eq!(out.page["sizes"], json!([3]));
    let w = &out.report["windows"][0];
    assert_eq!(w["plan"], "pro");
    assert_eq!(w["closure"], "ongoing");
    assert_eq!(out.raw.len(), 3);
    for (r, p) in out.raw.iter().zip(readings) {
        assert_eq!(r["timestamp"], at(p.hour).to_rfc3339());
        assert_eq!(r["plan"], p.plan);
        assert_eq!(r["used_percent"], 35.);
    }
    Ok(())
}

#[test]
fn plan_gaps_preserve_supported_boundaries() -> Result<()> {
    for kind in [
        "scheduled-compatible",
        "banked-reset-compatible",
        "global-reset-compatible",
    ] {
        let mut observations = vec![
            sample(0., 20.),
            sample(1., 70.),
            sample(21., 2.),
            sample(22., 10.),
        ];
        for p in &mut observations {
            p.credits = Some(if p.hour >= 21. && kind == "banked-reset-compatible" {
                1
            } else {
                2
            });
        }
        observations[1].plan = "";
        observations[2].plan = "";
        if kind == "scheduled-compatible" {
            observations[2].reset = Some(seconds(30.));
        }
        if kind == "global-reset-compatible" {
            observations.extend(observations.clone().into_iter().map(|p| Reading {
                limit: "other",
                ..p
            }));
        }
        let out = case(observations).run()?;
        let windows = out.report["windows"].as_array().unwrap();
        assert!(windows.iter().all(|w| w["plan"] == "pro"));
        let same: Vec<_> = windows
            .iter()
            .filter(|w| w["limit_id"] == "codex")
            .collect();
        assert_eq!(same.len(), 2);
        assert_eq!(same[0]["closure"], kind);
        for (key, i, used) in [("end", 0, 70.), ("start", 1, 2.)] {
            let r = out
                .raw
                .iter()
                .find(|r| r["limit_id"] == "codex" && r["timestamp"] == same[i][key])
                .unwrap();
            assert_eq!(r["used_percent"], used);
        }
    }
    Ok(())
}

#[test]
fn plan_is_limit_wide_but_windows_are_per_duration_not_slot() -> Result<()> {
    let mut readings = line(&[10., 20., 30.]);
    readings[1].slot = "secondary";
    readings[1].plan = "";
    for i in 0..3 {
        readings.push(Reading {
            minutes: 300,
            plan: "",
            ..sample(i as f64, 50. + i as f64)
        });
        readings.push(Reading {
            limit: "other",
            plan: "",
            ..sample(i as f64, 60. + i as f64)
        });
    }
    let out = case(readings).run()?;
    let windows = out.report["windows"].as_array().unwrap();
    assert_eq!(out.page["sizes"], json!([3, 3, 3]));
    assert_eq!(
        windows
            .iter()
            .map(|w| w["plan"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["pro", "pro", ""]
    );
    assert_eq!(
        out.raw.iter().find(|p| p["used_percent"] == 20.).unwrap()["slot"],
        "secondary"
    );
    Ok(())
}

#[test]
fn ambiguous_closure_caps_confidence_and_repeated_bins_do_not_reweight() -> Result<()> {
    let mut c = case(
        (0..=12)
            .map(|i| sample(i as f64, 5. * i as f64))
            .collect::<Vec<_>>(),
    );
    c.costs = (1..=12).map(|i| (i as f64, 50)).collect();
    c.live.push(sample(13., 0.));
    let out = c.run()?;
    let first = &out.report["windows"][0];
    assert_eq!(first["closure"], "early/unknown");
    assert_eq!(first["estimate"]["confidence"], "Medium");
    for i in 1..80 {
        c.live.insert(i + 2, sample(2. + i as f64 / 100., 10.));
    }
    let out = c.run()?;
    assert_eq!(out.page["sizes"], json!([92, 1]));
    let estimate = &out.report["windows"][0]["estimate"];
    assert_eq!(estimate["bins"], 13);
    assert_eq!(estimate["value"], 1000.);
    assert_eq!(estimate["confidence"], "Medium");
    Ok(())
}
