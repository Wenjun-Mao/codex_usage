//! Expected ranks come from fixture prices, not the report's own ordering.
mod chart_replacement_ledger;
use anyhow::Result;
use chart_replacement_ledger::{Event, Ledger, between, contains, event, range};
use serde_json::Value;

const ASTRA: &str = "gpt-6.3-astra";

fn sample(input: i64) -> Event<'static> {
    Event {
        stamp: "2026-12-28T12:00:02Z",
        ..event(ASTRA, input)
    }
}

fn dashboard(rows: &[Event]) -> Result<(Ledger, Value)> {
    let mut ledger = Ledger::new(rows, |_| Ok(()))?;
    ledger.now = "2026-12-31T15:00:35Z".parse()?;
    let page = ledger.report(&range("7d"))?;
    Ok((ledger, page))
}

fn keys(html: &str) -> Vec<&str> {
    between(
        html,
        r#"class="project-breakdown-matrix""#,
        r#"class="model-legend""#,
    )
    .split(r#"data-project-key=""#)
    .skip(1)
    .map(|s| s.split_once('"').unwrap().0)
    .collect()
}

fn projection<'a>(html: &'a str, unit: &str) -> &'a str {
    html.split_once(&format!("<div data-comparison-metric=\"{unit}\""))
        .map_or(html, |(_, tail)| tail)
}

fn explorer(ledger: &mut Ledger, page: &Value, metric: &str) -> Result<Value> {
    let mut current = page.clone();
    for (key, value) in [("metric", metric), ("view", "project")] {
        let nav = &current["breakdown_navigation"];
        if nav["state"][key] == value {
            continue;
        }
        let action = nav["actions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["state"][key] == value)
            .unwrap();
        let mut query = range("7d");
        query.insert("breakdown_action".into(), vec![action.to_string()]);
        current = ledger.report(&query)?;
    }
    Ok(current)
}

#[test]
fn cost_ranks_before_the_limit_and_reconciles_with_explorer() -> Result<()> {
    for count in [2, 11, 12, 13, 14, 27] {
        let names: Vec<_> = (1..count).map(|i| format!("Library{i:02}")).collect();
        // Each library costs $0.044 for 100,100 tokens. Render costs $0.44 for 15,000.
        let mut rows: Vec<_> = names
            .iter()
            .map(|name| Event {
                project: name,
                cached: 100_000,
                output: 100,
                ..sample(100_000)
            })
            .collect();
        rows.push(Event {
            project: "Render",
            output: 10_000,
            ..sample(5000)
        });
        for _ in 0..2 {
            let (mut ledger, page) = dashboard(&rows)?;
            let html = page["html"].as_str().unwrap();
            contains(html, &[r#"id="compare-scale-cost" value="cost" checked"#]);
            let details = between(
                html,
                r#"data-report-section="project-details""#,
                "</section>",
            );
            assert_eq!(details.matches("<tr><td>").count(), count);
            contains(
                details,
                &["<td>Render</td>", "<td class=\"num\">$0.4400</td>"],
            );
            for metric in ["cost", "tokens"] {
                let mut expected: Vec<_> = names.iter().map(String::as_str).collect();
                expected.insert(if metric == "cost" { 0 } else { count - 1 }, "Render");
                let shown = keys(projection(html, metric));
                assert_eq!(
                    shown,
                    &expected[..count.min(12)],
                    "{metric} with {count} projects"
                );
                let next = explorer(&mut ledger, &page, metric)?;
                let ranked: Vec<_> = next["html"]
                    .as_str()
                    .unwrap()
                    .split(r#"class="ub-rank""#)
                    .skip(1)
                    .take(10)
                    .map(|s| s.split_once("</a>").unwrap().0.rsplit('>').next().unwrap())
                    .collect();
                assert_eq!(ranked, &expected[..count.min(10)]);
            }
            if count == 13 {
                // Both of these fall outside one unfiltered top 12. Filtering must
                // see the whole population, not either chart's previous winners.
                let mut query = range("7d");
                query.insert(
                    "project_key".into(),
                    vec!["Render".into(), "Library12".into()],
                );
                let filtered = ledger.report(&query)?;
                let selected = filtered["html"].as_str().unwrap();
                assert_eq!(keys(projection(selected, "cost")), ["Render", "Library12"]);
                assert_eq!(
                    keys(projection(selected, "tokens")),
                    ["Library12", "Render"]
                );
                assert!(!selected.contains("Top 12 of"));
            }
            rows.reverse();
        }
    }
    Ok(())
}

#[test]
fn cost_membership_drives_both_the_model_legend_and_other() -> Result<()> {
    // The 8th model by tokens is the most expensive, the cheapest model is Luna.
    let mut rows: Vec<_> = [
        "gpt-5.4",
        "gpt-5.5",
        "gpt-6-luna",
        "gpt-6-sol",
        "gpt-6.1-terra",
        "gpt-6.1-sol",
        "gpt-6.2-sol",
    ]
    .into_iter()
    .map(|model| Event {
        model,
        cached: 100_000,
        ..sample(100_000)
    })
    .collect();
    rows.push(Event {
        output: 10_000,
        ..sample(5_000)
    });
    let (_, page) = dashboard(&rows)?;
    let html = page["html"].as_str().unwrap();
    for (unit, keep, omit, other) in [
        ("cost", ASTRA, "gpt-6-luna", "100,000 tokens, $0.0010"),
        ("tokens", "gpt-6-luna", ASTRA, "15,000 tokens, $0.4400"),
    ] {
        let segment = between(
            projection(html, unit),
            r#"class="project-breakdown-matrix""#,
            r#"class="model-legend""#,
        );
        let legend = between(projection(html, unit), r#"class="model-legend""#, "</div>");
        let mix = projection(
            between(
                html,
                r#"data-report-section="model-mix""#,
                r#"<details class="token-accounting""#,
            ),
            unit,
        )
        .split("data-comparison-metric=")
        .next()
        .unwrap();
        for part in [segment, legend, mix] {
            contains(part, &[keep, "Other"]);
            assert!(!part.contains(omit));
        }
        contains(mix, &[&format!("Other, {other}")]);
        assert_eq!(legend.matches("model-legend-item").count(), 8);
    }
    assert_eq!(html.matches(r#"class="model-summary-row""#).count(), 8);
    Ok(())
}

#[test]
fn price_coverage_agrees_across_headlines_hours_days_and_weeks() -> Result<()> {
    let unknown = Event {
        model: "no-price",
        ..sample(1)
    };
    let (_, page) = dashboard(std::slice::from_ref(&unknown))?;
    let kpis = between(
        page["html"].as_str().unwrap(),
        r#"class="kpis""#,
        "</section>",
    );
    assert_eq!(kpis.matches(r#"class="kpi-value">Unpriced"#).count(), 2);
    let (mut ledger, page) = dashboard(&[
        sample(100_000),
        unknown,
        Event {
            stamp: "2026-12-29T12:00:00Z",
            model: "no-price",
            ..sample(2)
        },
        Event {
            stamp: "2026-12-30T12:00:00Z",
            model: "gpt-6-luna",
            cached: 3,
            ..sample(3)
        },
    ])?;
    let html = page["html"].as_str().unwrap();
    contains(
        html,
        &[
            "$0.80 known",
            "&gt;99% of tokens priced",
            "2026-12-28: $0.8000 known, 100,001 tokens",
            "2026-12-28 12:00: $0.8000 known, 100,001 tokens",
            "2026-12-29 12:00: Unpriced, 2 tokens",
            "2026-12-30 12:00: &lt;$0.0001, 3 tokens",
        ],
    );
    let day = between(html, "2026-12-29: Unpriced, 2 tokens", "chart-tooltip");
    assert!(day.contains("--cost-h:0.00000%;--token-h:0.50000%"));
    let all = ledger.report(&range("all"))?;
    contains(
        all["html"].as_str().unwrap(),
        &["$0.8000 known, 100,006 tokens"],
    );
    Ok(())
}

#[test]
fn grouped_models_do_not_impersonate_real_names() -> Result<()> {
    let mut rows: Vec<_> = ["Other", "__codex_usage_other_models__"]
        .into_iter()
        .map(|model| Event {
            model,
            ..sample(10_000)
        })
        .collect();
    for (i, model) in ["m1", "m2", "m3", "m4", "m5", "m6", "m7"]
        .into_iter()
        .enumerate()
    {
        rows.push(Event {
            model,
            ..sample((i as i64 + 1) * 1000)
        });
    }
    let (_, page) = dashboard(&rows)?;
    let html = page["html"].as_str().unwrap();
    for (metric, remainder) in [("tokens", "3,000"), ("cost", "13,000")] {
        let legend = between(
            projection(html, metric),
            r#"class="model-legend""#,
            "</div>",
        );
        assert_eq!(legend.matches("model-color-slot-7").count(), 1);
        contains(legend, &[">Other</span>", ">Other (grouped)</span>"]);
        let mix = projection(
            html.split_once(r#"data-report-section="model-mix""#)
                .unwrap()
                .1,
            metric,
        );
        contains(
            mix,
            &[
                &format!("Other (grouped), {remainder} tokens"),
                "Other, 10,000 tokens",
            ],
        );
    }
    Ok(())
}

#[test]
fn known_costs_use_full_precision_and_both_roles_with_missing_rates() -> Result<()> {
    let (_, page) = dashboard(&[
        Event {
            project: "unknown",
            model: "no-price",
            ..sample(120_000)
        },
        Event {
            project: "partial",
            model: "no-price",
            ..sample(90_000)
        },
        Event {
            project: "partial",
            role: "subagent",
            ..sample(101)
        },
        Event {
            project: "cheap",
            ..sample(100)
        },
        Event {
            project: "combined",
            ..sample(60)
        },
        Event {
            project: "combined",
            role: "subagent",
            ..sample(60)
        },
    ])?;
    let html = page["html"].as_str().unwrap();
    let cost = projection(html, "cost");
    assert_eq!(keys(cost), ["combined", "partial", "cheap", "unknown"]);
    assert_eq!(
        keys(projection(html, "tokens")),
        ["unknown", "partial", "combined", "cheap"]
    );
    let row = between(
        cost,
        r#"data-project-key="unknown""#,
        r#"class="model-legend""#,
    );
    assert!(row.contains("Unpriced"));
    assert!(
        !row.split("project-role-cell-subagent")
            .next()
            .unwrap()
            .contains("$0.00")
    );
    contains(
        row,
        &[
            r#"project-role-cost-share">N/A"#,
            r#"project-role-metric-cost">$0.00"#,
        ],
    );
    contains(
        between(
            cost,
            r#"data-project-key="combined""#,
            r#"data-project-key="partial""#,
        ),
        &["&lt;$0.01", "50.0% of project API cost"],
    );
    contains(
        between(
            cost,
            r#"data-project-key="partial""#,
            r#"data-project-key="cheap""#,
        ),
        &["known", "Unpriced"],
    );
    let details = between(
        html,
        r#"data-report-section="project-details""#,
        "</section>",
    );
    contains(details, &["$0.0010", "$0.0008 known", "Unpriced"]);
    Ok(())
}
