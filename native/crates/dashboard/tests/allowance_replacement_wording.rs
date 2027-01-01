#[path = "allowance_replacement_fixture.rs"]
pub mod fixture;
use anyhow::Result;
use fixture::*;

// A 2 point/hour direct sample ending at a chosen UTC instant. Set the
// last reading from the requested remaining time, not from a renderer.
fn forecast(anchor: f64, remaining: i64, reset_after: i64, tz: &'static str) -> Result<Output> {
    let used = 100. - remaining as f64 / 1800.;
    let mut c = case([1., 0.5, 0.].map(|age| Reading {
        reset: Some(seconds(anchor) + reset_after),
        ..point(anchor - age, used - age * 2.)
    }));
    c.timezone = tz;
    let out = c.run()?;
    assert_eq!(
        out.rates()[0]["exhaustion"],
        (seconds(anchor) + remaining) as f64
    );
    Ok(out)
}

fn recent(out: &Output) -> &str {
    out.html
        .split_once("<p class=\"allowance-pace\">")
        .unwrap()
        .1
        .split_once("</p>")
        .unwrap()
        .0
}

const TORONTO: &str = "America/Toronto";
const OCT_2: f64 = 39. + 34. / 60.;

#[test]
fn observation_label_uses_the_selected_calendar_not_the_utc_prefix() -> Result<()> {
    let jan_1 = 92. * 24.; // Fixture starts at Oct 1, 2026 UTC.
    for (hour, zone, expected) in [
        (1., TORONTO, "2026-12-31"),
        (1., "UTC", "2027-01-01"),
        (4., TORONTO, "2026-12-31–2027-01-01"),
        (5., TORONTO, "2027-01-01"),
        (-6., "Asia/Kolkata", "2026-12-31–2027-01-01"),
    ] {
        let start = jan_1 + hour;
        let mut c = case(
            [0., 1., 2., 3., 4.].map(|i| point(start + i / 4., 20. * i).deadline(start + 168.)),
        );
        c.timezone = zone;
        c.costs = (1..=4).map(|i| (start + i as f64 / 4., 200)).collect();
        let out = c.run()?;
        let h = &out.report["headline"];
        assert_eq!(h["start"], at(start).to_rfc3339());
        assert_eq!(h["fit_end"], at(start + 1.).to_rfc3339());
        assert_eq!(h["estimate"]["value"], 1000.);
        let label = out
            .html
            .split_once("<p>Observed ")
            .unwrap()
            .1
            .split_once("</p>")
            .unwrap()
            .0;
        assert_eq!(label.split(" · ").next(), Some(expected), "{zone}, {hour}");
    }
    Ok(())
}

#[test]
fn unpriced_observation_label_uses_local_window_dates() -> Result<()> {
    let out = forecast(2., 3600, 86400, TORONTO)?;
    assert!(out.report["headline"].is_null());
    assert!(out.html.contains("Observed 2026-09-30</p>"));
    Ok(())
}

#[test]
fn dates_after_tomorrow_keep_the_full_local_date() -> Result<()> {
    // Oct 2 22:00 UTC to Oct 4 20:45 UTC.
    let out = forecast(46., 46 * 3600 + 2700, 5 * 86400, TORONTO)?;
    assert!(recent(&out).contains("2026-10-04, 16:45 EDT</time>"));
    assert!(recent(&out).contains("datetime=\"2026-10-04T16:45:00-04:00\""));
    Ok(())
}

#[test]
fn both_repeated_toronto_hours_keep_their_distinct_offsets() -> Result<()> {
    for (delay, abbr, offset) in [(900, "EDT", "-04:00"), (4500, "EST", "-05:00")] {
        let out = forecast(31. * 24. + 5., delay, 86400, TORONTO)?;
        let title = format!("2026-11-01 01:15 {abbr} (UTC{offset})");
        let tag = format!(
            "<time datetime=\"2026-11-01T01:15:00{offset}\" title=\"{title}\" aria-label=\"{title}\">today, 01:15 {abbr}</time>"
        );
        assert!(recent(&out).contains(&tag), "{}", recent(&out));
    }
    Ok(())
}

#[test]
fn fractional_positive_offset_crosses_local_midnight() -> Result<()> {
    let out = forecast(OCT_2, 4 * 3600 + 56 * 60, 5 * 86400, "Asia/Kolkata")?;
    assert!(recent(&out).contains("tomorrow, 02:00 IST</time>"));
    assert!(recent(&out).contains("title=\"2026-10-03 02:00 IST (UTC+05:30)\""));
    Ok(())
}

#[test]
fn near_reset_is_inclusive_in_both_directions_and_has_no_clock() -> Result<()> {
    for delta in [-900, 0, 900] {
        let out = forecast(OCT_2, 10800 + delta, 10800, TORONTO)?;
        assert!(recent(&out).contains("Estimated to run out near reset."));
        assert!(!recent(&out).contains("<time"));
    }
    Ok(())
}

#[test]
fn remaining_at_reset_does_not_display_a_runout_time() -> Result<()> {
    for (remaining, shown) in [(32.1, "32%"), (0.2, "less than 1%")] {
        // A 0.2 point/hour cycle puts even the small positive balance
        // outside the fifteen-minute near-reset interval.
        let mut c = case([10., 5., 0.].map(|age| Reading {
            reset: Some(seconds(OCT_2) + 10800),
            ..point(OCT_2 - age, 100. - remaining - 0.2 * (3. + age))
        }));
        c.timezone = TORONTO;
        let out = c.run()?;
        assert!((out.rates()[2]["reset_balance"].as_f64().unwrap() - remaining).abs() < 1e-10);
        let cycle = out
            .html
            .split_once("Cycle average ·")
            .unwrap()
            .1
            .split_once("</p>")
            .unwrap()
            .0;
        assert!(cycle.contains(&format!("About {shown} would remain at reset.")));
        assert!(!cycle.contains("<time"));
    }
    Ok(())
}

#[test]
fn gap_rounding_affects_only_the_presented_interval() -> Result<()> {
    for (gap, label) in [
        (119 * 3600 + 960, "4d 23h"),
        (112 * 3600 + 300, "4d 16h"),
        (95 * 3600 + 540, "3d 23h"),
        (23 * 3600 + 3540, "1d"),
        (48 * 3600, "2d"),
        (960, "16m"),
    ] {
        let out = forecast(OCT_2, 7200, 7200 + gap, TORONTO)?;
        let row = &out.rates()[0];
        assert_eq!(
            row["reset"].as_f64().unwrap() - row["exhaustion"].as_f64().unwrap(),
            gap as f64
        );
        assert!(recent(&out).contains(&format!("~{label} before reset.")));
    }
    Ok(())
}

#[test]
fn meter_and_accessibility_show_remaining_not_used() -> Result<()> {
    let out = case([Reading {
        reset: None,
        ..point(0., 17.)
    }])
    .run()?;
    let meter = out
        .html
        .split_once("<meter ")
        .unwrap()
        .1
        .split_once("</meter>")
        .unwrap()
        .0;
    let value = meter
        .split_once("value=\"")
        .unwrap()
        .1
        .split_once('"')
        .unwrap()
        .0;
    assert_eq!(value.parse::<f64>()?, 83.);
    for attr in [
        "aria-label=\"codex · 7 days percentage remaining\"",
        "aria-describedby=\"allowance-observation-0\"",
        "aria-valuetext=\"83% remaining\"",
    ] {
        assert!(meter.contains(attr), "{attr}");
    }
    assert!(
        out.html
            .contains("class=\"muted allowance-observation\">Current reading ·")
    );
    assert!(out.html.contains("17% used · 83% remaining"));
    for role in ["role=\"progressbar\"", "role=\"meter\""] {
        assert!(!out.html.contains(role));
    }
    for rule in [
        "appearance: none",
        "::-webkit-meter-optimum-value",
        "::-webkit-meter-suboptimum-value",
        "::-webkit-meter-even-less-good-value",
        "::-moz-meter-bar",
        "background: var(--accent, var(--astra",
        "background: var(--surface-soft, var(--soft",
        ".plan-allowance summary:focus-visible",
        ".allowance-observation {",
    ] {
        assert!(usage_dashboard::CSS.contains(rule), "{rule}");
    }
    Ok(())
}

#[test]
fn compact_rows_keep_exact_spans_local_times_and_accessible_offsets() -> Result<()> {
    // Set independent endpoints for 43h42, 23h51 and 1h. Intermediate
    // observations avoid discontinuities and fill the Daily coverage gaps.
    let capture = |minutes: i32, used: f64| {
        point(OCT_2 - f64::from(minutes) / 60., used).deadline(6. * 24. + 19. + 50. / 60.)
    };
    let mut rows = vec![
        capture(2622, 80. - 20. * 2622. / 1751.),
        capture(2200, 47.),
        capture(1800, 44.),
        capture(1431, 80. - 20. * 1431. / 731.),
    ];
    for i in (1..=11).rev() {
        rows.push(capture(i * 120, 76. - 3. * f64::from(i)));
    }
    rows.extend([
        capture(60, 80. - 20. * 60. / 296.),
        capture(30, 78.),
        capture(0, 80.),
    ]);
    let mut c = case(rows);
    c.timezone = TORONTO;
    let out = c.run()?;
    let tags = regex::Regex::new("<[^>]+>")?;
    let data = out
        .html
        .split("<p class=\"allowance-pace\">")
        .skip(1)
        .map(|s| s.split_once("</p>").unwrap().0)
        .collect::<Vec<_>>();
    assert_eq!(data.len(), 3);
    for (p,(expected,date)) in data.iter().zip([
        ("Recent · 1h: Estimated to run out today, 16:30 EDT · ~4d 23h before reset.","2026-10-02 16:30"),
        ("Daily · 23h 51m: Estimated to run out today, 23:45 EDT · ~4d 16h before reset.","2026-10-02 23:45"),
        ("Cycle average · 1d 19h 42m: Estimated to run out tomorrow, 16:45 EDT · ~3d 23h before reset.","2026-10-03 16:45")
    ]) {
        assert_eq!(tags.replace_all(p,""),expected);
        let title=format!("{date} EDT (UTC-04:00)");
        assert!(p.contains(&format!("title=\"{title}\" aria-label=\"{title}\"")));
    }
    Ok(())
}

#[test]
fn quarter_hour_rounding_crosses_midnight_and_the_fall_back_transition() -> Result<()> {
    let autumn = forecast(31. * 24. + 5. + 50. / 60., 1200, 7200, TORONTO)?;
    assert!(recent(&autumn).contains("today, 01:15 EST</time>"));
    assert!(recent(&autumn).contains("title=\"2026-11-01 01:15 EST (UTC-05:00)\""));
    let midnight = 3. + 50. / 60.;
    let next = forecast(midnight, 1200, 7200, TORONTO)?;
    assert!(recent(&next).contains("tomorrow, 00:15 EDT</time>"));
    assert!(recent(&next).contains("2026-10-01"));
    let close = forecast(midnight, 1200, 2099, TORONTO)?;
    assert!(recent(&close).contains("near reset"));
    let mut c = case([5., 2.5, 0.].map(|age| Reading {
        reset: Some(seconds(midnight) + 2099),
        ..point(midnight - age, 100. - 0.4 * (age + 3899. / 3600.))
    }));
    c.timezone = TORONTO;
    let tiny = c.run()?;
    assert!((tiny.rates()[2]["reset_balance"].as_f64().unwrap() - 0.2).abs() < 1e-10);
    assert!(tiny.html.contains("less than 1%"));
    assert_eq!(tiny.rates()[2]["anchor"], seconds(midnight) as f64);
    Ok(())
}
