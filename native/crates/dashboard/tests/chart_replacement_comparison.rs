mod chart_replacement_ledger;
use anyhow::Result;
use chart_replacement_ledger::{Event, Ledger, between, contains, event, range};
use regex::Regex;
use serde_json::json;
use usage_query::{Group, Selection, Usage, summarize};
use usage_view::{credits, number};

const SOL: &str = "gpt-5.6-sol";
const TERRA: &str = "gpt-5.6-terra";
const LUNA: &str = "gpt-5.6-luna";

fn report(rows: &[Event]) -> Result<String> {
    let mut page = Ledger::new(rows, |_| Ok(()))?.report(&range("all"))?;
    Ok(page["html"].take().as_str().unwrap().to_owned())
}

fn child(model: &str, n: i64) -> Event<'_> {
    Event {
        role: "subagent",
        ..event(model, n)
    }
}

fn legend(html: &str) -> &str {
    between(
        html,
        r#"<div class="model-legend" aria-label="Model colors">"#,
        "</div>",
    )
}

fn controls(html: &str) {
    let toolbar = between(
        html,
        r#"<section class="usage-comparison""#,
        r#"<div class="comparison-charts">"#,
    );
    contains(
        toolbar,
        &[
            r#"id="compare-scale-tokens" value="tokens">"#,
            r#"id="compare-scale-cost" value="cost" checked"#,
            r#"<label for="compare-scale-tokens">Tokens</label>"#,
            r#"<label for="compare-scale-cost">API cost</label>"#,
            r#"aria-label="Compare chart bars by""#,
        ],
    );
}

#[test]
fn role_segments_and_mix_share_one_model_key() -> Result<()> {
    let html = report(&[
        event(SOL, 600),
        event(TERRA, 400),
        child(TERRA, 75),
        child(LUNA, 25),
    ])?;
    for section in [
        "daily-cost",
        "hourly-heatmap",
        "project-breakdown",
        "project-details",
        "model-mix",
        "model-details",
    ] {
        assert!(html.contains(&format!(r#"data-report-section="{section}""#)));
    }
    controls(&html);
    contains(
        &html,
        &[
            r#"class="project-breakdown-chart" role="group""#,
            r#"class="project-breakdown-matrix" role="table""#,
            r#"class="project-breakdown-header" role="row""#,
            r#"class="project-role-cell project-role-cell-root""#,
            r#"class="project-role-cell project-role-cell-subagent""#,
            r#"role="group" aria-label="demo Root tasks"#,
            r#"tabindex="0" aria-label="demo, Root tasks, gpt-5.6-sol, 600 tokens, 54.5% of project"#,
            r#"class="project-role-metric-cost">&lt;$0.01"#,
        ],
    );
    for label in ["Root tasks", "Subagents"] {
        let heading =
            format!(r#"<span class="role-column-heading" role="columnheader">{label}</span>"#);
        assert_eq!(html.matches(&heading).count(), 1);
    }
    let key = legend(&html);
    for (model, slot) in [(SOL, 1), (TERRA, 2), (LUNA, 3)] {
        assert_eq!(key.matches(&format!(">{model}</span>")).count(), 1);
        assert!(key.contains(&format!(
            r#"class="model-color-slot-{slot}"></span></span>{model}</span>"#
        )));
        for class in ["model-segment", "model-mix-fill"] {
            assert!(html.contains(&format!(r#"class="{class} model-color-slot-{slot}""#)));
        }
    }
    Ok(())
}

#[test]
fn empty_roles_and_tiny_subagent_shares_still_have_accessible_labels() -> Result<()> {
    let full =
        r#"class="project-role-fill" style="--token-width:100.0000%;--cost-width:100.0000%""#;
    for (row, absent) in [
        (event(SOL, 10), "Subagents"),
        (child(TERRA, 10), "Root tasks"),
    ] {
        let html = report(&[row])?;
        assert_eq!(html.matches(full).count(), 1);
        assert!(html.contains(&format!(r#"aria-label="demo {absent}, no usage""#)));
    }
    let html = report(&[event(SOL, 9999), child(TERRA, 1)])?;
    assert_eq!(html.matches(full).count(), 2);
    assert!(html.contains("demo, Subagents, gpt-5.6-terra, 1 tokens, 0.0% of project"));
    assert!(!html.contains("--token-width:1.0000%"));
    let header = between(
        &html,
        r#"<div class="project-breakdown-header" role="row">"#,
        "</div>",
    );
    assert_eq!(header.matches(r#"role="columnheader""#).count(), 4);
    assert_eq!(header.matches("Root tasks").count(), 1);
    assert_eq!(header.matches("Subagents").count(), 1);
    contains(
        &html,
        &[
            ".project-breakdown-header, .project-breakdown-row { display: contents; }",
            "grid-column: 1 / -1;",
            "grid-template-columns: minmax(120px, 190px) minmax(190px, 1fr) minmax(190px, 1fr) max-content;",
        ],
    );
    Ok(())
}

const FILL: &str = r#"<div class="project-role-fill""#;
const MIX: &str = r#"<span class="model-mix-fill model-color-slot-[0-9]+""#;

fn project_rows(html: &str) -> impl Iterator<Item = &str> {
    between(
        html,
        r#"class="project-breakdown-matrix""#,
        r#"<div class="model-legend""#,
    )
    .split(r#"<div class="project-breakdown-row" role="row" "#)
    .skip(1)
}

fn project_row<'a>(html: &'a str, key: &str) -> &'a str {
    let attr = format!(r#"data-project-key="{key}""#);
    project_rows(html)
        .find(|row| row.starts_with(&attr))
        .unwrap()
}

fn widths(html: &str, opening: &str) -> Vec<(f64, f64)> {
    let pattern = Regex::new(&format!(
        r#"{opening} style="--token-width:([0-9.]+)%;--cost-width:([0-9.]+)%""#
    ))
    .unwrap();
    pattern
        .captures_iter(html)
        .map(|caps| {
            let values = [1, 2].map(|i| {
                let n = caps[i].parse::<f64>().unwrap();
                assert_eq!(&caps[i], format!("{n:.4}"));
                n
            });
            values.into()
        })
        .collect()
}

#[test]
fn each_role_uses_its_own_column_maximum() -> Result<()> {
    let html = report(&[
        Event {
            project: "alpha",
            ..event(SOL, 1000)
        },
        Event {
            project: "alpha",
            ..child(TERRA, 10)
        },
        Event {
            project: "beta",
            ..event(SOL, 500)
        },
        Event {
            project: "beta",
            ..child(TERRA, 20)
        },
    ])?;
    let alpha = project_row(&html, "alpha");
    let beta = project_row(&html, "beta");
    assert_eq!(widths(alpha, FILL), [(100., 100.), (50., 50.)]);
    assert_eq!(widths(beta, FILL), [(50., 50.), (100., 100.)]);
    Ok(())
}

#[test]
fn equal_token_widths_diverge_on_the_shared_dollar_scale() -> Result<()> {
    let html = report(&[
        Event {
            project: "sol-project",
            ..event(SOL, 1000)
        },
        Event {
            project: "luna-project",
            ..event(LUNA, 1000)
        },
    ])?;
    let luna = project_row(&html, "luna-project");
    let fills = widths(luna, FILL);
    assert_eq!(fills.len(), 1);
    let cost = fills[0];
    assert_eq!(cost.0, 100.);
    assert!(cost.1 > 0. && cost.1 < 100.);
    for class in [
        "project-role-fill",
        "project-role-cost-share",
        "model-mix-fill",
    ] {
        assert!(html.contains(&format!(
            "#compare-scale-cost:checked ~ .comparison-charts .{class}"
        )));
    }
    let combined = report(&[event(SOL, 1000), event(LUNA, 1000)])?;
    controls(&combined);
    assert_eq!(
        widths(&combined, MIX),
        [(100., 100.), cost, cost, (100., 100.)]
    );
    assert!(combined.contains("#compare-scale-cost:checked ~ .comparison-charts .model-mix-fill"));
    Ok(())
}

#[test]
fn unpriced_usage_has_no_cost_fill_at_either_level() -> Result<()> {
    let html = report(&[Event {
        project: "unpriced",
        ..event("unpriced-model", 1000)
    }])?;
    let project = project_row(&html, "unpriced");
    assert_eq!(widths(project, FILL), [(100., 0.)]);
    assert_eq!(
        project
            .matches("--token-width:100.0000%;--cost-width:0.0000%")
            .count(),
        2
    );
    let root = project.split("project-role-cell-subagent").next().unwrap();
    assert!(root.contains(r#"<span class="project-role-metric-cost">Unpriced</span>"#));
    assert!(!root.contains("$0.00"));
    Ok(())
}

fn details<'a>(html: &'a str, kind: &str) -> &'a str {
    between(
        html,
        &format!(r#"<section class="report-table-section" data-report-section="{kind}-details">"#),
        "</section>",
    )
}

#[test]
fn model_overflow_is_visual_only_even_beyond_two_hundred_models() -> Result<()> {
    let names: Vec<_> = (0..8).map(|i| format!("model-{i}")).collect();
    let mut rows = vec![event(SOL, 100), child("unknown-model", 5)];
    rows.extend(
        names
            .iter()
            .enumerate()
            .map(|(i, m)| event(m, 20 - i as i64)),
    );
    let html = report(&rows)?;
    contains(
        details(&html, "project"),
        &[
            r#"<th class="num">Root Tokens</th>"#,
            r#"<th class="num">Subagent Tokens</th>"#,
            r#"<td class="num">5</td>"#,
        ],
    );
    contains(
        &html,
        &[
            r#"<td class="num">100</td>"#,
            "API-excluded",
            "without credit rates",
        ],
    );
    assert!(!html.contains("__codex_usage_other_models__"));
    assert!(legend(&html).contains(r#"class="model-color-slot-7"></span></span>Other</span>"#));
    let model = details(&html, "model");
    assert!(model.contains(r#"<th scope="row">unknown-model</th>"#));
    for name in names {
        assert!(model.contains(&format!(r#"<th scope="row">{name}</th>"#)));
    }
    let names: Vec<_> = (0..201).map(|i| format!("model-{i:03}")).collect();
    let html = report(&names.iter().map(|m| event(m, 1)).collect::<Vec<_>>())?;
    let model = details(&html, "model");
    for class in ["model-summary-row", "model-breakdown-row"] {
        assert_eq!(model.matches(&format!(r#"class="{class}""#)).count(), 201);
    }
    for name in names {
        assert_eq!(
            model
                .matches(&format!(r#"<th scope="row">{name}</th>"#))
                .count(),
            1
        );
    }
    Ok(())
}

fn check_detail(row: &str, g: &Group) {
    let (label, cells) = row.split_once("</td>").unwrap();
    assert_eq!(label, g.label);
    let values: Vec<_> = cells
        .split(r#"<td class="num">"#)
        .skip(1)
        .map(|s| s.split_once("</td>").unwrap().0)
        .collect();
    let t = &g.total;
    assert_eq!(
        values,
        [
            number(t.total()),
            number(g.roles[0].total()),
            number(g.roles[1].total()),
            number(t.tokens[0]),
            number(t.tokens[1]),
            number(t.tokens[2]),
            number(t.tokens[3]),
            format!("${:.4}", t.usd),
            credits(t.credits),
            number(t.unpriced()),
            number(t.unknown_credits),
        ]
    );
}

fn check_bar(row: &str, key: &str, g: &Group) {
    assert!(row.starts_with(&format!(r#"data-project-key="{key}">"#)));
    let label = &g.label;
    assert_eq!(between(row, r#"role="rowheader">"#, "</span>"), label);
    let total = &g.total;
    let n = total.total();
    let tokens = if n < 1000 {
        n.to_string()
    } else {
        format!("{}.0K", n / 1000)
    };
    assert_eq!(
        between(
            row,
            r#"class="breakdown-bar-value" role="cell">"#,
            r#"<small class="overview-share">"#
        ),
        if n < 1000 {
            format!("{tokens} | &lt;$0.01 | {:.1} cr", total.credits)
        } else {
            format!("{tokens} | ${:.2} | {:.1} cr", total.usd, total.credits)
        }
    );
    let mut cells = row
        .split(r#"class="project-role-cell project-role-cell-"#)
        .skip(1);
    let roles = [
        ("root", "Root tasks", SOL, 1),
        ("subagent", "Subagents", TERRA, 2),
    ];
    for (i, (kind, role, model, slot)) in roles.into_iter().enumerate() {
        let cell = cells.next().unwrap();
        assert!(cell.starts_with(&format!(r#"{kind}" role="cell" data-role-label="{role}""#)));
        let t = &g.roles[i];
        if t.total() == 0 {
            assert!(cell.contains(&format!(r#"aria-label="{label} {role}, no usage""#)));
            assert!(!cell.contains("model-segment"));
            continue;
        }
        // Each populated role has a single, independently priced model.
        let part = &g.models[model].roles[i];
        assert_eq!(part.responses, 1);
        assert_eq!(
            (part.tokens, part.usd, part.credits),
            (t.tokens, t.usd, t.credits)
        );
        let count = number(t.total());
        let share = format!(
            "{:.1}% of project tokens",
            t.total() as f64 / n as f64 * 100.
        );
        let cost = format!("{:.1}% of project API cost", t.usd / total.usd * 100.);
        let usd = format!("${:.4}", t.usd);
        let group = between(cell, r#"<div class="project-role-group""#, ">");
        assert_eq!(
            between(group, r#"aria-label=""#, "\""),
            format!("{label} {role}, {count} tokens, {usd}, {share}, {cost}")
        );
        assert_eq!(cell.matches(r#"class="model-segment "#).count(), 1);
        let segment = between(cell, r#"<span class="model-segment "#, ">");
        assert!(segment.starts_with(&format!(r#"model-color-slot-{slot}""#)));
        let cr = format!("{:.1} credits", part.credits);
        assert_eq!(
            between(segment, r#"aria-label=""#, "\""),
            format!("{label}, {role}, {model}, {count} tokens, {share}, {usd}, {cost}, {cr}")
        );
    }
    assert!(cells.next().is_none());
}

#[test]
fn top_twelve_are_the_ordered_prefix_of_all_project_details() -> Result<()> {
    let keys: Vec<_> = (0..13).map(|i| format!("project-{i:02}")).collect();
    let labels: Vec<_> = (0..13).rev().map(|i| format!("Workspace {i:02}")).collect();
    let all = range("all");
    let now = "2026-10-09T12:00:00Z".parse()?;
    let selection = Selection::parse(&all, &json!({"timezone":"UTC"}), now)?;
    for (tied, mixed) in [(false, false), (true, false), (false, true)] {
        let mut rows = Vec::new();
        for (i, project) in keys.iter().enumerate() {
            let i = i as i64;
            let root = if mixed {
                (120 - 2 * i) * 1000
            } else if tied {
                100
            } else {
                100 - i
            };
            rows.push(Event {
                project,
                ..event(SOL, root)
            });
            if mixed {
                rows.push(Event {
                    project,
                    ..child(TERRA, (10 + i) * 1000)
                });
            }
        }
        for _ in 0..2 {
            let mut data = Usage::default();
            let mut db = Ledger::new(&rows, |db| {
                for (key, label) in keys.iter().zip(&labels) {
                    db.execute(
                        "update ledger_projects set label=? where project_key=?",
                        [label, key],
                    )?;
                }
                data = summarize(db, &selection, &usage_account::price_book(db)?)?;
                Ok(())
            })?;
            let page = db.report(&all)?;
            let html = page["html"].as_str().unwrap();
            let table: Vec<_> = details(html, "project").split("<tr><td>").skip(1).collect();
            let tokens = html
                .split_once(r#"<div data-comparison-metric="tokens">"#)
                .map_or(html, |(_, tokens)| tokens);
            let bars: Vec<_> = project_rows(tokens).collect();
            assert_eq!((data.projects.len(), table.len(), bars.len()), (13, 13, 12));
            // The fixture's explicit order is the oracle for Tokens, not API cost.
            for (i, key) in keys.iter().enumerate() {
                let g = &data.projects[key];
                assert_eq!(g.label, labels[i]);
                check_detail(table[i], g);
                if i < 12 {
                    check_bar(bars[i], key, g);
                }
            }
            rows.reverse();
        }
    }
    Ok(())
}
