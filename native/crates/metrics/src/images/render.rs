use super::{Coverage, Estimate, Group, Money, Summary};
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
    if m.estimated_operation_count > m.credit_equivalent_operation_count
        && m.estimated_low == m.estimated_high
    {
        let v = m.estimated_low;
        parts.push(if v < 1.0 {
            format!("est. {}", fmt(v))
        } else if dollars {
            format!("est. ${v:.2}")
        } else {
            format!("est. {v:.2} credits")
        });
    } else if m.estimated_operation_count > 0 {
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

fn outcomes(s: &Summary) -> String {
    let mut details = Vec::new();
    if s.attempted_count != 0 {
        details.push(format!("{} attempted", s.attempted_count));
    }
    if s.failed_count != 0 {
        details.push(format!("{} failed", s.failed_count));
    }
    details.join(", ")
}

fn succeeded(s: &Summary) -> String {
    metric("Succeeded", number(s.succeeded_count), &outcomes(s))
}

fn scenario(html: &mut String, e: &Estimate, explain: bool) {
    write!(
        html,
        concat!(
            r#"<div class="image-estimates"><span>Estimated tokens</span>"#,
            "<span><b>{}</b> image output</span><span><b>{}</b> image input</span>",
            "<span><b>{}</b> prompt</span></div>"
        ),
        number(e.image_output_tokens),
        number(e.image_input_tokens),
        number(e.text_input_tokens)
    )
    .unwrap();
    if explain {
        write!(
            html,
            concat!(
                r#"<details class="image-assumptions"><summary>Estimate basis</summary>"#,
                r#"<p class="muted">GPT Image 2 proxy for {} {}. Medium quality unless recorded. "#,
                "Output depends on size, with a 1,224-token average when no size matches. ",
                "Uncached inputs: 319 prompt tokens per output and 1,424 image tokens per recorded reference ({}). "
            ),
            number(e.outputs), if e.outputs == 1 { "output" } else { "outputs" }, number(e.reference_count)
        ).unwrap();
        if e.blended_outputs != 0 {
            write!(html, "Where reference counts are unknown ({}), the estimate uses 3,050 image input tokens per output instead. ", number(e.blended_outputs)).unwrap();
        }
        html.push_str("These are not measured usage or account debits. Image values are excluded from language totals and Project Economics.</p></details>");
    }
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
        r#"<div class="image-activity-heading"><div><h2 id="image-activity-heading">Image Generation</h2>"#
    ));
    if total.estimate.is_none() {
        html.push_str(r#"<p class="muted">Ledger-only image operations. Image values are separate from language tokens, costs, and Project Economics; prompts and image contents are never retained.</p>"#);
    }
    html.push_str(r#"</div><span class="image-activity-source">Separate accounting</span></div>"#);
    if total.operation_count == 0 {
        return html + &empty(coverage) + "</section>";
    }
    if let Some(e) = &total.estimate {
        write!(
            html,
            r#"<dl class="image-activity-metrics">{}{}{}{}</dl>"#,
            metric(
                "Operations",
                number(total.operation_count),
                &outcomes(total)
            ),
            metric(
                "Outputs",
                number(total.output_count),
                &format!("{} successful operations", number(total.succeeded_count))
            ),
            metric("API equivalent", amount(&total.api_usd, true), ""),
            metric("Standard credits", amount(&total.credits, false), "")
        )
        .unwrap();
        scenario(&mut html, e, true);
    } else {
        write!(
            html,
            r#"<dl class="image-activity-metrics">{}{}{}{}</dl>"#,
            metric("Operations", number(total.operation_count), ""),
            metric("Outputs", number(total.output_count), ""),
            succeeded(total),
            metric("API equivalent", amount(&total.api_usd, true), "")
        )
        .unwrap();
    }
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
                r#"<dl class="image-activity-metrics">{}{}{}{}</dl>"#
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
        if let Some(e) = &s.estimate {
            scenario(&mut html, e, false);
        }
        html.push_str("</details>");
    }
    html + "</div></section>"
}
