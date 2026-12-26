use super::summary::{share, tenths};
mod grouping;
use anyhow::Result;
use serde_json::Value;
use std::fmt::Write;
use usage_query::{Coverage, Economics, Group, Metrics, Usage};
use usage_view::{adaptive_usd, compact, decimal, escape, model_order, number};

fn metric(s: &mut String, name: &str, value: &str, detail: &str) {
    write!(
        s,
        "<div><dt>{name}</dt><dd>{}</dd><span>{}</span></div>",
        escape(value),
        escape(detail)
    )
    .unwrap();
}
fn prices(m: &Metrics, turn: bool) -> String {
    if turn {
        format!(
            "{} of {} turns priceable",
            number(m.priced_turn_count),
            number(m.turn_count)
        )
    } else {
        format!(
            "{} of {} responses priceable",
            number(m.priced_response_count),
            number(m.response_count)
        )
    }
}
fn observations(m: &Metrics) -> String {
    format!(
        "{} responses across {} turns",
        number(m.response_count),
        number(m.turn_count)
    )
}
fn coverage(c: &Coverage) -> String {
    format!(
        "{} of {} responses; {:.0}% of tokens; {} responses and {} tokens have no turn ID",
        number(c.measured_responses),
        number(c.total_responses),
        share(c.measured_tokens as f64, c.total_tokens as f64),
        number(c.total_responses - c.measured_responses),
        number(c.total_tokens - c.measured_tokens)
    )
}
fn ratio(n: f64, m: &Metrics, short: bool) -> String {
    if m.turn_count == 0 {
        return "Unavailable".into();
    }
    let v = n / m.turn_count as f64;
    if short && v >= 1e12 {
        // Economics labels stop at billions, even for larger workloads.
        format!("{}B", decimal(v / 1e9, 2, true))
    } else if short {
        compact(v, "tokens", true).replace(' ', "")
    } else {
        tenths(v)
    }
}
fn small(m: &Metrics) -> &'static str {
    if (1..5).contains(&m.turn_count) {
        r#"<span class="project-economics-small-sample">Small sample</span>"#
    } else {
        ""
    }
}
fn usd(v: Option<f64>) -> String {
    adaptive_usd(&[v]).remove(0)
}
fn metrics(e: &Economics, all: bool) -> String {
    let m = &e.metrics;
    let c = &e.coverage;
    let mut s = String::from("<dl class=\"project-economics-metrics\">");
    if all {
        metric(
            &mut s,
            "Average cost / turn",
            &usd(m.average_cost_per_turn),
            &prices(m, true),
        );
        metric(
            &mut s,
            "Median cost / turn",
            &usd(m.median_cost_per_turn),
            "Priceable turns only",
        );
    } else {
        metric(
            &mut s,
            "Average cost / response",
            &usd(m.average_cost_per_response),
            &prices(m, false),
        );
        metric(
            &mut s,
            "Responses / turn",
            &ratio(m.response_count as f64, m, false),
            &observations(m),
        );
    }
    let detail = if all { observations(m) } else { coverage(c) };
    metric(
        &mut s,
        "Tokens / turn",
        &ratio(m.token_count as f64, m, false),
        &detail,
    );
    metric(
        &mut s,
        "Turn coverage",
        &format!(
            "{:.0}% responses",
            share(c.measured_responses as f64, c.total_responses as f64)
        ),
        &coverage(c),
    );
    s.push_str("</dl>");
    s
}

// The expanded disclosure uses normalized decimal notation, not the
// bounded comparison label. Powers of ten retain their positive exponent.
fn exact_usd(n: f64) -> String {
    let plain = n.to_string();
    if n != 0. && n.abs() < 1e-6 {
        format!("${n:e}")
    } else if n != 0. && !plain.contains('.') && plain.ends_with('0') {
        format!("${n:e}").replace('e', "e+")
    } else {
        format!("${plain}")
    }
}

fn cell(value: Option<f64>, label: &str, denominator: &str, full: bool) -> String {
    let Some(n) = value else { return escape(label) };
    let label = escape(label);
    if !full {
        return format!("<span title=\"{denominator}\">{label}</span>");
    }
    let exact = exact_usd(n);
    format!(
        r#"<span title="Exact API-equivalent USD {exact}; {denominator}">{label}</span><small class="project-economics-exact">Exact: {exact}</small>"#
    )
}
fn table(name: &str, kind: &str, title: &str, heads: &[&str], body: &str) -> String {
    let mut s = format!(
        "<div class=\"table-wrap project-economics-table-wrap\"><table class=\"project-economics-{kind}\" aria-label=\"{title} for {name}\"><thead><tr><th scope=\"col\">Model</th>"
    );
    for head in heads {
        let attrs = match *head {
            "Cost / resp." => {
                r#" class="num" aria-label="Average API-equivalent cost per response" title="Average API-equivalent cost per response""#
            }
            "Cost / turn" => {
                r#" class="num" aria-label="Average API-equivalent cost per turn" title="Average API-equivalent cost per turn""#
            }
            "Response coverage" | "Token coverage" | "Priceability" => "",
            _ => r#" class="num""#,
        };
        write!(s, "<th scope=\"col\"{attrs}>{head}</th>").unwrap();
    }
    write!(s, "</tr></thead><tbody>{body}</tbody></table></div>").unwrap();
    s
}
fn project(group: &Group, label: &str) -> String {
    let title = escape(label);
    let m = &group.economics.metrics;
    let mut models: Vec<_> = group.models.iter().collect();
    models.sort_by_cached_key(|(name, _)| model_order(name));
    let resp = adaptive_usd(
        &models
            .iter()
            .map(|(_, e)| e.economics.metrics.average_cost_per_response)
            .collect::<Vec<_>>(),
    );
    let turns = adaptive_usd(
        &models
            .iter()
            .map(|(_, e)| e.economics.metrics.average_cost_per_turn)
            .collect::<Vec<_>>(),
    );
    let mut primary = String::new();
    let mut detail = String::new();
    for (i, (model, row)) in models.iter().enumerate() {
        let name = escape(model);
        let m = &row.economics.metrics;
        let c = &row.economics.coverage;
        let per_response = prices(m, false);
        let per_turn = prices(m, true);
        write!(primary,r#"<tr><th scope="row">{name}</th><td class="num">{}</td><td class="num">{}</td><td class="num" title="{}">{}</td><td class="num" title="{}">{}</td><td class="num">{}{}</td></tr>"#,
            cell(m.average_cost_per_response, &resp[i], &per_response, false),
            cell(m.average_cost_per_turn, &turns[i], &per_turn, false),
            observations(m),ratio(m.response_count as f64,m,false),coverage(c),
            ratio(m.token_count as f64,m,true),number(m.turn_count),small(m)).unwrap();
        write!(detail, "<tr><th scope=\"row\">{name}</th>").unwrap();
        for value in [
            number(row.total.total()),
            format!(
                "{:.1}%",
                share(row.total.total() as f64, group.total.total() as f64)
            ),
            format!("{:.1}%", share(row.total.usd, group.total.usd)),
            number(m.turn_count),
            cell(m.average_cost_per_turn, &turns[i], &per_turn, true),
            cell(
                m.average_cost_per_response,
                &usd(m.average_cost_per_response),
                &per_response,
                true,
            ),
        ] {
            write!(detail, "<td class=\"num\">{value}</td>").unwrap();
        }
        for value in [
            format!(
                "{} / {} ({:.0}%); {} missing turn IDs",
                number(c.measured_responses),
                number(c.total_responses),
                share(c.measured_responses as f64, c.total_responses as f64),
                number(c.total_responses - c.measured_responses)
            ),
            format!(
                "{} / {} ({:.0}%); {} missing-turn tokens",
                number(c.measured_tokens),
                number(c.total_tokens),
                share(c.measured_tokens as f64, c.total_tokens as f64),
                number(c.total_tokens - c.measured_tokens)
            ),
            format!(
                "{} / {} responses; {} / {} turns",
                number(m.priced_response_count),
                number(m.response_count),
                number(m.priced_turn_count),
                number(m.turn_count)
            ),
        ] {
            write!(detail, "<td>{value}</td>").unwrap();
        }
        detail.push_str("</tr>");
    }
    let first = table(
        &title,
        "models",
        "Per-model comparison",
        &[
            "Cost / resp.",
            "Cost / turn",
            "Responses / turn",
            "Tokens / turn",
            "Measured turns",
        ],
        &primary,
    );
    let more = table(
        &title,
        "legacy",
        "Detailed totals and coverage",
        &[
            "Total tokens",
            "Token share",
            "Cost share",
            "Measured turns",
            "Average cost / turn",
            "Average cost / response",
            "Response coverage",
            "Token coverage",
            "Priceability",
        ],
        &detail,
    );
    format!(
        r#"<details class="project-economics-project"><summary><span class="project-economics-project-name">{title}{}</span><span class="project-economics-project-summary">{} tokens | {} / turn | {} turns</span></summary><div class="project-economics-project-body">{}{first}<details class="project-economics-secondary"><summary>Totals, shares, coverage and priceability</summary><p class="muted project-economics-secondary-help">Totals include all positive responses, including those without a turn ID. Turn averages use measured turns only; cost averages use fully priced responses or turns. Exact average API-equivalent costs and their measured denominators are shown in this detail.</p>{more}</details></div></details>"#,
        small(m),
        number(group.total.total()),
        escape(&usd(m.average_cost_per_turn)),
        number(m.turn_count),
        metrics(&group.economics, false)
    )
}

pub fn render(data: &Usage, compact: bool, group: Option<&Value>) -> Result<String> {
    let mut s=r#"<section class="section project-economics" data-report-section="project-economics" aria-labelledby="project-economics-heading">"#.to_string();
    if data.projects.is_empty() {
        s.push_str(r#"<h2 id="project-economics-heading">Project Economics</h2><p class="muted">No positive ledger usage is available for project economics.</p></section>"#);
        return Ok(s);
    }
    s.push_str(r#"<div class="project-economics-heading"><div><h2 id="project-economics-heading">Project Economics</h2><p class="muted">Turn measures use selected responses with a non-empty turn ID. Per-model measures use that model&#x27;s own usage. Response cost averages use fully priced responses; turn cost averages use fully priced turns. Token totals include input (including cached input) and output.</p></div><span class="project-economics-source">Ledger only</span></div>"#);
    let e = &data.all.economics;
    write!(s,r#"<section class="project-economics-benchmark" aria-label="Weighted all-project benchmark"><div class="project-economics-benchmark-heading"><strong>Weighted all-project benchmark</strong><span>{} measured turns</span></div>{}</section>"#,number(e.metrics.turn_count),metrics(e,true)).unwrap();
    if compact {
        let count = data.projects.len();
        let noun = if count == 1 { "project" } else { "projects" };
        write!(
            s,
            r#"<details class="project-economics-list"><summary>{} {noun}</summary>"#,
            number(count)
        )
        .unwrap();
    }
    s.push_str(
        r#"<div class="project-economics-projects" aria-label="Project economics details">"#,
    );
    let projects = data.by_tokens();
    if let Some(config) = group {
        grouping::append(&mut s, projects, config)?;
    } else {
        for (_, g) in projects {
            s.push_str(&project(g, &g.label));
        }
    }
    s.push_str("</div>");
    if compact {
        s.push_str("</details>");
    }
    s.push_str("</section>");
    Ok(s)
}
