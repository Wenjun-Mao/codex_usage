mod chart_replacement_ledger;
use anyhow::Result;
use chart_replacement_ledger::{Event, Ledger, between, contains, event, range};

const ASTRA: &str = "gpt-6.3-astra";
const NOW: &str = "2026-12-28T17:00:00Z";

fn mixed() -> Event<'static> {
    Event {
        stamp: NOW,
        cached: 80000,
        write: 5000,
        output: 2000,
        ..event(ASTRA, 100000)
    }
}

#[test]
fn all_three_compositions_show_the_same_known_read_counterfactual() -> Result<()> {
    let mut ledger = Ledger::new(&[mixed()], |_| Ok(()))?;
    ledger.now = NOW.parse()?;
    let report = ledger.report(&range("today"))?;
    let html = report["html"].as_str().unwrap();
    let body = between(
        html,
        r#"data-report-section="cost-composition""#,
        r#"data-report-section="model-mix""#,
    );
    for text in [
        "15,000 tokens",
        "80,000 tokens",
        "5,000 tokens",
        "2,000 tokens",
        "$0.1200",
        "$0.0320",
        "$0.0500",
        "$0.0800",
        "$0.6080",
        "68.3% reduction",
        "$0.8900",
        "80,000 of 80,000 reads priced",
    ] {
        assert_eq!(
            body.matches(&if text.ends_with("tokens") {
                format!(">{text}<")
            } else {
                text.to_owned()
            })
            .count(),
            3,
            "{text}"
        );
    }
    contains(
        body,
        &[
            "Cost by project",
            "Cost by model",
            "Not subscription savings",
        ],
    );
    Ok(())
}

#[test]
fn incomplete_and_invalid_components_are_not_free_or_extrapolated() -> Result<()> {
    let unknown = || Event {
        stamp: NOW,
        cached: 8000,
        output: 500,
        ..event("unknown", 10000)
    };
    let cases = [
        (vec![mixed(), unknown()], "$0.6080 known", "$0.8900 known"),
        (
            vec![unknown()],
            "Unpriced",
            "Cache read discount unavailable",
        ),
        (
            vec![Event {
                write: 30000,
                ..mixed()
            }],
            "Inconsistent token components",
            "discount unavailable",
        ),
    ];
    for (rows, first, second) in cases {
        let mut ledger = Ledger::new(&rows, |_| Ok(()))?;
        ledger.now = NOW.parse()?;
        let report = ledger.report(&range("today"))?;
        let html = report["html"].as_str().unwrap();
        let body = between(
            html,
            r#"data-report-section="cost-composition""#,
            "Cost by project",
        );
        contains(body, &[first, second]);
        if !first.starts_with("Inconsistent") {
            contains(
                html,
                &[" price-gap", "Striped hours include unpriced tokens"],
            );
        }
        assert!(!body.contains("discount <strong>$0.0000"));
    }
    Ok(())
}

#[test]
fn role_stacks_preserve_both_repeated_local_hours_and_skip_spring_gap() -> Result<()> {
    let mut ledger = Ledger::new(
        &[
            Event {
                stamp: "2026-11-01T05:05:00Z",
                ..event("gpt-5.4", 100000)
            },
            Event {
                stamp: "2026-11-01T06:05:00Z",
                role: "subagent",
                ..event("gpt-5.4", 200000)
            },
            Event {
                stamp: "2026-03-08T07:05:00Z",
                ..event("gpt-5.4", 300000)
            },
        ],
        |_| Ok(()),
    )?;
    ledger.zone = "America/Toronto";
    for (now, hours) in [("2026-11-01T19:00:00Z", 25), ("2026-03-08T19:00:00Z", 23)] {
        ledger.now = now.parse()?;
        let report = ledger.report(&range("today"))?;
        let html = report["html"].as_str().unwrap();
        let body = between(html, r#"data-report-section="hourly-usage""#, "</section>");
        assert_eq!(
            body.matches(r#"class="chart-bar-hit daily-bar-hit""#)
                .count(),
            hours
        );
        if hours == 25 {
            let early = between(body, "01:00 UTC-04:00:", "chart-tooltip");
            let late = between(body, "01:00 UTC-05:00:", "chart-tooltip");
            contains(
                early,
                &[
                    "Root tasks: $0.2500",
                    "--cost-h:50.00000%",
                    "--cost-sub:0.00000%",
                ],
            );
            contains(
                late,
                &[
                    "Subagents: $0.5000",
                    "--token-h:100.00000%",
                    "--token-sub:100.00000%",
                ],
            );
        } else {
            assert!(html.contains("2026-03-08 02:00: Skipped by clock change"));
            assert!(!body.contains("02:00 UTC"));
            contains(body, &["03:00 UTC-04:00", "Root tasks: $0.7500"]);
        }
    }
    Ok(())
}

#[test]
fn fractional_clock_changes_keep_real_starts_and_chronological_trend_slots() -> Result<()> {
    for (zone, first, second, starts, count) in [
        (
            "Pacific/Chatham",
            "2026-04-04T13:40:00Z",
            "2026-04-04T14:05:00Z",
            ["03:00 UTC+13:45", "02:45 UTC+12:45"],
            26,
        ),
        (
            "Pacific/Chatham",
            "2026-09-26T13:55:00Z",
            "2026-09-26T14:05:00Z",
            ["02:00 UTC+12:45", "03:45 UTC+13:45"],
            24,
        ),
        (
            "Australia/Lord_Howe",
            "2026-04-04T14:55:00Z",
            "2026-04-04T15:05:00Z",
            ["01:00 UTC+11:00", "01:30 UTC+10:30"],
            25,
        ),
    ] {
        let mut ledger = Ledger::new(
            &[
                Event {
                    stamp: first,
                    ..event("gpt-5.4", 100000)
                },
                Event {
                    stamp: second,
                    ..event("gpt-5.4", 200000)
                },
            ],
            |_| Ok(()),
        )?;
        ledger.zone = zone;
        ledger.now = second.parse()?;
        let report = ledger.report(&range("today"))?;
        let html = report["html"].as_str().unwrap();
        let body = between(html, r#"data-report-section="hourly-usage""#, "</section>");
        assert_eq!(
            body.matches(r#"class="chart-bar-hit daily-bar-hit""#)
                .count(),
            count,
            "{zone} {first}"
        );
        let [a, b] = starts;
        assert!(
            body.contains(a) && body.contains(b),
            "{zone} {first} {a}, {b}"
        );
        assert!(body.find(a) < body.find(b), "{zone} {first}");
        assert!(
            between(body, a, "chart-tooltip").contains("100,000 tokens"),
            "first offset bucket in {zone}"
        );
        assert!(between(body, b, "chart-tooltip").contains("200,000 tokens"));
    }
    Ok(())
}

#[test]
fn heatmap_preserves_a_repeated_hour_with_activity_on_only_one_side() -> Result<()> {
    let mut ledger = Ledger::new(
        &[Event {
            stamp: "2026-11-01T06:10:00Z",
            ..event("gpt-5.4", 100000)
        }],
        |_| Ok(()),
    )?;
    ledger.zone = "America/Toronto";
    ledger.now = "2026-11-01T18:00:00Z".parse()?;
    let report = ledger.report(&range("today"))?;
    let html = report["html"].as_str().unwrap();
    let heat = between(
        html,
        r#"data-report-section="hourly-heatmap""#,
        "</section>",
    );
    let cell = between(heat, r#"aria-label="2026-11-01 01:00: "#, "\">");
    assert!(
        cell.contains("UTC-04:00: No usage, UTC-05:00: $0.2500"),
        "{cell}"
    );
    assert_eq!(heat.matches(r#"role="gridcell""#).count(), 24);
    Ok(())
}
