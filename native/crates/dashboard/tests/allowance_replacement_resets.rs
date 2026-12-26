#[path = "allowance_replacement_fixture.rs"]
pub mod fixture;
use anyhow::Result;
use fixture::*;
use serde_json::{Value, json};

fn p(hour: f64, used: f64) -> Reading {
    Reading {
        credits: Some(2),
        ..point(hour, used).deadline(6.)
    }
}
fn missing(hour: f64, used: f64) -> Reading {
    Reading {
        reset: None,
        ..p(hour, used)
    }
}

#[test]
fn task_refinement_conserves_dollars_and_rejects_stale_captures() -> Result<()> {
    let mut c = case([
        p(0., 80.),
        p(0.9, 90.),
        p(1., 0.).deadline(8.),
        p(2., 20.).deadline(8.),
        p(3., 40.).deadline(8.),
        p(4., 0.).deadline(10.),
        p(5., 25.).deadline(10.),
    ]);
    c.tasks = vec![
        p(0.95, 0.).deadline(8.),
        p(3.95, 0.).deadline(10.),
        p(4.1, 95.).deadline(8.),
    ];
    c.costs = vec![
        (0.94, 1),
        (0.95, 2),
        (1., 3),
        (3.94, 5),
        (3.95, 7),
        (4., 11),
        (5., 13),
    ];
    let out = c.run()?;
    let [current, closed, initial] = out.periods() else {
        panic!("expected three periods")
    };
    for (new, old, h) in [(current, closed, 3.95), (closed, initial, 0.95)] {
        assert_eq!(new["start"], seconds(h) as f64);
        assert_eq!(new["start"], old["end"]);
    }
    assert_eq!(current["next_reset"], seconds(10.));
    for (row, used, cost) in [(current, 25., 31.), (closed, 40., 10.), (initial, 90., 1.)] {
        assert_eq!(row["allowance_used"], used);
        assert_eq!(row["usage_usd"], cost);
    }
    assert_eq!(
        out.periods()
            .iter()
            .map(|r| r["usage_usd"].as_f64().unwrap())
            .sum::<f64>(),
        42.
    );
    assert_eq!(closed["usage_usd_min"], 5.);
    assert_eq!(closed["usage_usd_max"], 11.);
    let stale = out
        .raw
        .iter()
        .position(|r| r["timestamp"] == at(4.1).to_rfc3339())
        .unwrap();
    let has_stale = |row: &Value| {
        row["capture_indices"]["values"]
            .as_object()
            .unwrap()
            .values()
            .any(|n| n == stale)
    };
    let uncertain = out.page["reset_history"]["uncertain"].as_array().unwrap();
    assert!(uncertain.iter().any(has_stale));
    assert!(!out.periods().iter().any(has_stale));
    assert_eq!(out.page["count"], 10);
    assert_eq!(
        out.periods()
            .iter()
            .map(|p| p["capture_indices"]["size"].as_u64().unwrap())
            .sum::<u64>(),
        9
    );
    Ok(())
}

#[test]
fn credit_decrease_alone_does_not_reset_the_week() -> Result<()> {
    let out = case([
        p(0., 20.),
        Reading {
            credits: Some(1),
            ..p(1., 25.)
        },
        Reading {
            credits: Some(1),
            ..p(2., 30.)
        },
    ])
    .run()?;
    assert_eq!(out.periods().len(), 1);
    assert_eq!(out.periods()[0]["allowance_used"], 30.);
    Ok(())
}

#[test]
fn rebase_jitter_or_one_transient_deadline_does_not_create_periods() -> Result<()> {
    for live in [
        vec![
            p(0., 20.),
            p(1., 21.).deadline(7.),
            Reading {
                reset: Some(seconds(7.) + 59),
                ..p(2., 22.)
            },
        ],
        vec![p(0., 80.), p(1., 0.).deadline(8.), p(2., 85.), p(3., 90.)],
    ] {
        assert_eq!(case(live).run()?.periods().len(), 1);
    }
    Ok(())
}

#[test]
fn small_restart_and_missing_metadata_keep_reset_evidence() -> Result<()> {
    let small = case([p(0., 3.), p(1., 0.).deadline(8.), p(2., 1.).deadline(8.)]).run()?;
    assert_eq!(small.periods().len(), 2);
    assert_eq!(small.periods()[0]["boundary"], "early reset");
    let gap = case([
        p(0., 80.),
        missing(0.5, 85.),
        p(1., 0.).deadline(8.),
        p(2., 10.).deadline(8.),
    ])
    .run()?;
    assert_eq!(gap.periods().len(), 2);
    Ok(())
}

#[test]
fn missing_clock_does_not_move_a_scheduled_deadline() -> Result<()> {
    let out = case([p(0., 80.), missing(7., 10.), p(8., 20.).deadline(14.)]).run()?;
    let [new, old] = out.periods() else {
        panic!("expected two periods")
    };
    for k in ["earliest", "latest"] {
        assert_eq!(new["reset_opening"][k], seconds(6.) as f64);
    }
    assert_eq!(new["observed_start"], seconds(7.) as f64);
    assert_eq!(new["meter_end"], 20.);
    assert_eq!(old["meter_end"], 80.);
    Ok(())
}

#[test]
fn delayed_clock_preserves_both_price_bounds() -> Result<()> {
    let mut c = case([p(0., 80.), missing(1., 0.), p(2., 20.).deadline(8.)]);
    c.costs = vec![(0.5, 10), (2., 20)];
    c.unpriced = vec![(0.5, 7)];
    let out = c.run()?;
    let [new, old] = out.periods() else {
        panic!("expected two periods")
    };
    assert_eq!(new["reset_opening"]["earliest"], seconds(0.) as f64);
    assert_eq!(new["reset_opening"]["latest"], seconds(2.) as f64);
    assert_eq!(new["usage_usd_min"], 20.);
    assert_eq!(new["usage_usd_max"], 30.);
    assert_eq!(new["unpriced_tokens_max"], 7);
    assert_eq!(old["meter_end"], 80.);
    Ok(())
}

#[test]
fn consecutive_restarts_and_clock_only_changes_are_distinct() -> Result<()> {
    let consecutive = case([p(0., 80.), p(1., 30.).deadline(8.), p(2., 0.).deadline(10.)]).run()?;
    assert_eq!(consecutive.periods().len(), 3);
    let rebase = case([p(0., 80.), p(1., 0.).deadline(8.), p(2., 10.).deadline(9.)]).run()?;
    assert_eq!(rebase.periods().len(), 2);
    Ok(())
}

#[test]
fn active_limits_and_durations_do_not_duplicate_account_dollars() -> Result<()> {
    let rival = |limit, h, v| Reading { limit, ..p(h, v) };
    for (other, extra) in [
        ("review", rival("review", 1., 20.)),
        ("alpha", rival("alpha", 1., 20.)),
        (
            "review",
            Reading {
                minutes: 300,
                ..p(0., 10.)
            },
        ),
    ] {
        let mut c = case([p(0., 20.), rival(other, 0., 10.), p(1., 30.)]);
        c.extra_buckets.push(extra);
        c.costs = vec![(0., 10), (1., 20)];
        let out = c.run()?;
        let anchors = out.report["status"]["active_buckets"].as_array().unwrap();
        assert_eq!(anchors.len(), 2);
        if extra.limit == "alpha" {
            // Probe order, not the order in which the fixture inserted the rows.
            assert_eq!(anchors[0]["limit_id"], "alpha");
            assert_eq!(anchors[1]["limit_id"], "codex");
            for anchor in anchors {
                assert_eq!(anchor["duration_minutes"], 10080);
            }
        }
        assert_eq!(out.periods().len(), 1);
        let period = &out.periods()[0];
        assert_eq!(period["limit_id"], "codex");
        assert_eq!(period["duration_minutes"], 10080);
        assert_eq!(period["usage_usd"], 30.);
    }
    Ok(())
}

#[test]
fn disputed_task_times_do_not_narrow_possible_usage() -> Result<()> {
    let mut c = case([p(0., 80.), p(1., 0.).deadline(8.), p(2., 20.).deadline(8.)]);
    c.unpriced = vec![(0.5, 7)];
    let out = c.run()?;
    let current = &out.periods()[0];
    assert_eq!(current["unpriced_tokens"], 0);
    assert_eq!(current["unpriced_tokens_max"], 7);
    c.tasks = vec![p(0.5, 0.).deadline(8.), p(0.5, 70.).deadline(8.)];
    let out = c.run()?;
    let current = &out.periods()[0];
    assert_eq!(current["start"], seconds(1.) as f64);
    assert_eq!(current["reset_opening"]["earliest"], seconds(0.) as f64);
    Ok(())
}

#[test]
fn simultaneous_official_plan_conflict_is_not_a_vote() -> Result<()> {
    let out = case([
        p(0., 20.),
        p(1., 30.),
        Reading {
            plan: "plus",
            ..p(1., 40.)
        },
        p(2., 50.),
    ])
    .run()?;
    assert_eq!(out.periods().len(), 1);
    let period = &out.periods()[0];
    assert_eq!(period["allowance_used"], 50.);
    assert_eq!(period["plan"], "pro");
    assert_eq!(
        period["capture_indices"],
        json!({"size":2,"values":{"0":0,"1":3}})
    );
    let uncertain = out.page["reset_history"]["uncertain"].as_array().unwrap();
    let mut indices = uncertain
        .iter()
        .flat_map(|u| u["capture_indices"]["values"].as_object().unwrap().values())
        .map(|v| v.as_u64().unwrap())
        .collect::<Vec<_>>();
    indices.sort();
    assert_eq!(json!(indices), json!([1, 2]));
    Ok(())
}
