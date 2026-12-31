mod chart_replacement_ledger;
use anyhow::Result;
use chart_replacement_ledger::{Event, Ledger, between, contains, event, range};

#[test]
fn presets_hide_daily_sections_but_a_single_custom_date_keeps_them() -> Result<()> {
    let mut db = Ledger::new(
        &[
            event("gpt-6-sol", 10),
            Event {
                stamp: "2026-10-08T10:00:00Z",
                ..event("gpt-6-sol", 10)
            },
        ],
        |_| Ok(()),
    )?;
    let daily = [
        r#"data-report-section="daily-cost""#,
        "Daily usage",
        "Daily Details",
    ];
    for kind in ["today", "yesterday"] {
        let page = db.report(&range(kind))?;
        let html = page["html"].as_str().unwrap();
        for marker in daily {
            assert!(!html.contains(marker));
        }
        contains(
            html,
            &[
                r#"data-report-section="hourly-usage""#,
                "Hourly usage",
                r#"data-report-section="hourly-heatmap""#,
                "Hourly Heatmap",
                r#"aria-label="Usage chart comparison""#,
                "Project Breakdown",
                "Model Mix",
            ],
        );
    }
    let mut q = range("custom");
    for field in ["start_date", "end_date"] {
        q.insert(field.into(), vec!["2026-10-09".into()]);
    }
    let page = db.report(&q)?;
    let html = page["html"].as_str().unwrap();
    contains(html, &daily);
    assert!(!html.contains("2026-10-08 10:00"));
    Ok(())
}

#[test]
fn thirty_days_keeps_only_the_selected_daily_bars() -> Result<()> {
    let rows = [
        "2025-12-31T10:00:00Z",
        "2026-01-01T10:00:00Z",
        "2026-01-30T10:00:00Z",
    ]
    .map(|stamp| Event {
        stamp,
        ..event("gpt-5.5", 100)
    });
    check_daily_bars(&rows, "2026-01-30T12:00:00Z", &["2026-01-01", "2026-01-30"])?;
    let interior = Event {
        stamp: "2026-09-01T10:00:00Z",
        ..event("gpt-5.5", 10)
    };
    check_daily_bars(&[interior], "2026-09-06T12:00:00Z", &["2026-09-01"])
}

fn check_daily_bars(rows: &[Event], now: &str, expected: &[&str]) -> Result<()> {
    let mut db = Ledger::new(rows, |_| Ok(()))?;
    db.now = now.parse()?;
    let page = db.report(&range("30d"))?;
    let html = page["html"].as_str().unwrap();
    let trend = between(html, r#"data-report-section="daily-cost""#, "Daily Details");
    contains(
        trend,
        &[
            "<h2>Daily usage</h2>",
            r#"aria-label="Daily usage by task role""#,
        ],
    );
    for id in ["cost-trend-week", "cost-trend-month"] {
        assert!(!html.contains(&format!(r#"id="{id}""#)));
    }
    assert!(!trend.contains(r#"aria-label="Cost trend period""#));
    assert!(!trend.contains("temporal-week") && !trend.contains("temporal-month"));
    let dates: Vec<_> = trend
        .split(r#"<span class="chart-tooltip-main">"#)
        .skip(1)
        .map(|s| s.split_once("</span>").unwrap().0)
        .collect();
    assert_eq!(dates, expected);
    Ok(())
}

#[test]
fn cost_trend_preserves_a_half_unit_tie_across_daily_subtotals() -> Result<()> {
    // $4.21875 exactly at $5/M. Naive addition of daily amounts loses one bit.
    let rows = [
        ("2026-10-05T10:00:00Z", 305_888),
        ("2026-10-06T10:00:00Z", 267_707),
        ("2026-10-07T10:00:00Z", 270_155),
    ]
    .map(|(stamp, tokens)| Event {
        stamp,
        ..event("gpt-5.5", tokens)
    });
    let mut db = Ledger::new(&rows, |_| Ok(()))?;
    let page = db.report(&range("all"))?;
    let html = page["html"].as_str().unwrap();
    let trend = between(html, r#"data-report-section="daily-cost""#, "Daily Details");
    assert_eq!(trend.matches("$4.2188 | 843,750 tokens").count(), 2);
    assert_eq!(trend.matches("$4.2188, 843,750 tokens").count(), 2);
    Ok(())
}

#[test]
fn local_sunday_and_monday_split_the_same_utc_date_across_year_week() -> Result<()> {
    let mut db = Ledger::new(
        &[
            Event {
                stamp: "2026-01-05T04:30:00Z",
                ..event("gpt-5.5", 100)
            },
            Event {
                stamp: "2026-01-05T05:30:00Z",
                ..event("gpt-5.5", 200)
            },
        ],
        |_| Ok(()),
    )?;
    db.zone = "America/Toronto";
    db.now = "2026-01-05T12:00:00Z".parse()?;
    let page = db.report(&range("all"))?;
    let html = page["html"].as_str().unwrap();
    let daily = between(html, r#"data-report-section="daily-details""#, "</section>");
    let dates: Vec<_> = daily
        .split("<tr><td>")
        .skip(1)
        .map(|r| r.split_once("</td>").unwrap().0)
        .collect();
    assert_eq!(dates, ["2026-01-04", "2026-01-05"]);
    let weeks = between(
        html,
        r#"class="daily-bar-chart temporal-week""#,
        r#"class="daily-bar-chart temporal-month""#,
    );
    let labels: Vec<_> = weeks
        .split(r#"class="chart-bar-hit daily-bar-hit" tabindex="0" aria-label=""#)
        .skip(1)
        .map(|s| s.split_once('"').unwrap().0)
        .collect();
    assert_eq!(
        labels,
        [
            "Dec 29, 2025\u{2013}Jan 4, 2026: $0.0005, 100 tokens",
            "Jan 5\u{2013}11, 2026: $0.0010, 200 tokens"
        ]
    );
    Ok(())
}

#[test]
fn missing_and_future_models_warn_with_exact_token_counts() -> Result<()> {
    for (model, stamp, input, cached, output, count) in [
        ("unknown", "2026-04-29T10:00:00Z", 25, 0, 0, "25"),
        (
            "gpt-5.6-pro",
            "2026-07-09T10:00:00Z",
            1000,
            100,
            50,
            "1,050",
        ),
    ] {
        let mut db = Ledger::new(
            &[Event {
                stamp,
                cached,
                output,
                ..event(model, input)
            }],
            |_| Ok(()),
        )?;
        db.now = stamp.parse()?;
        let page = db.report(&range("all"))?;
        let html = page["html"].as_str().unwrap();
        contains(
            html,
            &[
                &format!(r#"<th scope="row">{model}</th>"#),
                &format!("No price data is available for {count} tokens"),
                &format!("API USD excludes {count} tokens from models without API USD rates"),
            ],
        );
    }
    Ok(())
}
