use super::{Coverage, Group, Money, Summary};
use std::fmt::Write;
use usage_view::{escape, number};

fn amount(m: &Money, dollars: bool) -> String {
    let fmt = |v: f64| {
        if dollars {
            format!("${v:.4}")
        } else {
            format!("{v:.4} credits")
        }
    };
    let mut parts = Vec::new();
    if m.exact_operation_count > 0 {
        parts.push(format!("exact {}", fmt(m.exact_amount)));
    }
    if m.estimated_operation_count > 0 {
        parts.push(format!(
            "estimated {}\u{2013}{}",
            fmt(m.estimated_low),
            fmt(m.estimated_high)
        ));
    }
    if m.unpriced_operation_count > 0 {
        parts.push(format!("{} unpriced", m.unpriced_operation_count));
    }
    if parts.is_empty() {
        "No priceable operations".into()
    } else {
        parts.join("; ")
    }
}

fn metric(label: &str, value: String, details: &str) -> String {
    let small = if details.is_empty() {
        String::new()
    } else {
        format!("<small>{}</small>", escape(details))
    };
    format!(
        "<div><dt>{label}</dt><dd>{}</dd>{small}</div>",
        escape(&value)
    )
}

fn succeeded(s: &Summary) -> String {
    let mut details = Vec::new();
    if s.attempted_count != 0 {
        details.push(format!("{} attempted", s.attempted_count));
    }
    if s.failed_count != 0 {
        details.push(format!("{} failed", s.failed_count));
    }
    metric("Succeeded", number(s.succeeded_count), &details.join(", "))
}

fn empty(c: &Coverage) -> String {
    if c.complete {
        return r#"<p class="muted">No image-generation activity was found for this selection.</p>"#.into();
    }
    let pending = c
        .tasks_total
        .saturating_sub(c.tasks_completed)
        .saturating_sub(c.tasks_unavailable);
    format!(
        concat!(
            r#"<p class="muted">No recorded image-generation activity was found for this selection. "#,
            "Historical image coverage is incomplete, so this selection may omit earlier activity. ",
            "{} complete, {} pending, {} unavailable task owners across {} artifacts.</p>"
        ),
        number(c.tasks_completed),
        number(pending),
        number(c.tasks_unavailable),
        number(c.artifacts_total)
    )
}

pub(super) fn section(
    total: &Summary,
    models: &[Group],
    projects: &[Group],
    coverage: &Coverage,
) -> String {
    let mut html = String::from(concat!(
        r#"<section class="section image-activity" data-report-section="image-activity" aria-labelledby="image-activity-heading">"#,
        r#"<div class="image-activity-heading"><div><h2 id="image-activity-heading">Image Generation</h2>"#,
        r#"<p class="muted">Ledger-only image operations. Image values are separate from language tokens, costs, and Project Economics; prompts and image contents are never retained.</p>"#,
        r#"</div><span class="image-activity-source">Separate accounting</span></div>"#
    ));
    if total.operation_count == 0 {
        return html + &empty(coverage) + "</section>";
    }
    write!(
        html,
        r#"<dl class="image-activity-metrics">{}{}{}{}</dl>"#,
        metric("Operations", number(total.operation_count), ""),
        metric("Outputs", number(total.output_count), ""),
        succeeded(total),
        metric("API equivalent", amount(&total.api_usd, true), "")
    )
    .unwrap();
    html.push_str(concat!(
        r#"<div class="table-wrap"><table><thead><tr><th>Model evidence</th>"#,
        r#"<th class="num">Operations</th><th class="num">Outputs</th>"#,
        r#"<th class="num">API equivalent</th><th class="num">Codex credits</th></tr></thead><tbody>"#
    ));
    for model in models {
        let s = &model.summary;
        write!(
            html,
            concat!(
                r#"<tr><th scope="row">{}</th><td class="num">{}</td><td class="num">{}</td>"#,
                r#"<td class="num">{}</td><td class="num">{}</td></tr>"#
            ),
            escape(&model.label),
            number(s.operation_count),
            number(s.output_count),
            amount(&s.api_usd, true),
            amount(&s.credits, false)
        )
        .unwrap();
    }
    html.push_str(r#"</tbody></table></div><div class="image-activity-projects" aria-label="Image generation by project">"#);
    for project in projects {
        let s = &project.summary;
        write!(
            html,
            concat!(
                r#"<details class="image-activity-project"><summary><span>{}</span>"#,
                r#"<span class="image-activity-project-summary">{} operations "#,
                "\u{b7} {} outputs \u{b7} {}</span></summary>",
                r#"<dl class="image-activity-metrics">{}{}{}{}</dl></details>"#
            ),
            escape(&project.label),
            number(s.operation_count),
            number(s.output_count),
            amount(&s.api_usd, true),
            succeeded(s),
            metric("API equivalent", amount(&s.api_usd, true), ""),
            metric("Codex credits", amount(&s.credits, false), ""),
            metric(
                "Unpriced API operations",
                number(s.api_usd.unpriced_operation_count),
                ""
            )
        )
        .unwrap();
    }
    html + "</div></section>"
}
