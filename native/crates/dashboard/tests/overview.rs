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
            assert!(!body.contains("02:00 UTC"));
            contains(body, &["03:00 UTC-04:00", "Root tasks: $0.7500"]);
        }
    }
    Ok(())
}
