use std::fmt::Write;
use usage_query::{Selection, Usage};
use usage_view::{credits, escape, money, number};

// These chart and economics labels use fixed binary-float rounding, unlike
// the decimal-based estimates in the KPI and token accounting sections.
pub fn tenths(n: f64) -> String {
    let rounded = format!("{n:.1}");
    match rounded.split_once('.') {
        Some((whole, fraction)) => format!("{}.{fraction}", number(whole)),
        None => "Unavailable".into(),
    }
}

pub fn share(actual: f64, total: f64) -> f64 {
    if total > 0. {
        actual / total * 100.
    } else {
        0.
    }
}

pub fn kpis(data: &Usage, s: &Selection, partial: bool) -> String {
    let t = &data.all.total;
    let [input, cached, _, _, _, total] = t.tokens;
    let mut html = format!(
        r#"<div class="usage-view-context"><div class="muted summary-line">Usage range: {} | Pricing table as of {}</div><div class="muted summary-line">Pricing uses rates effective at each usage event. Codex credits are Standard-rate estimates; the ledger cannot identify Fast usage.</div></div><section class="kpis" aria-label="Usage summary">"#,
        escape(&s.label),
        usage_account::PRICING_AS_OF
    );
    let items = [
        (
            "Total Tokens",
            number(total),
            format!("{} usage events", number(t.responses)),
        ),
        (
            "API-Equivalent Cost",
            money(t.usd),
            format!(
                "{:.0}% of tokens priced",
                share((total - t.unpriced()) as f64, total as f64)
            ),
        ),
        (
            "Codex Credits",
            credits(t.credits),
            format!(
                "{:.0}% of tokens credit-priced",
                share((total - t.unknown_credits) as f64, total as f64)
            ),
        ),
        (
            "Cache Hit Share",
            format!("{:.1}%", share(cached as f64, input as f64)),
            format!("{} cached input", number(cached)),
        ),
        (
            "API-Excluded Tokens",
            number(t.unpriced()),
            if t.unknown_credits > 0 {
                format!("{} without credit rates", number(t.unknown_credits))
            } else if t.unpriced() > 0 {
                "covered by Codex credit rates".into()
            } else {
                "models without USD API rates".into()
            },
        ),
    ];
    for (label, value, detail) in items {
        write!(html,r#"<div class="kpi"><div class="kpi-label">{label}</div><strong class="kpi-value">{}</strong><div class="kpi-detail">{detail}</div></div>"#,escape(&value)).unwrap();
    }
    html.push_str("</section>");
    if t.unpriced() > 0 {
        write!(html,"<p class=\"notice\">API USD excludes {} tokens from models without API USD rates. Codex credit estimates are shown separately.</p>",number(t.unpriced())).unwrap();
    }
    let missing = data
        .all
        .models
        .values()
        .map(|m| m.total.unpriced().min(m.total.unknown_credits))
        .sum::<i64>();
    if missing > 0 {
        write!(html,"<p class=\"notice warn\">No price data is available for {} tokens; these models have neither API USD nor Codex credit rates.</p>",number(missing)).unwrap();
    }
    if total == 0 {
        let msg = if partial {
            "No verified usage in this selection."
        } else {
            "No Codex usage was found for this report range."
        };
        write!(html, "<p class=\"notice\">{msg}</p>").unwrap();
    }
    html
}

pub fn activity(data: &Usage) -> String {
    let mut html=r#"<section class="section agent-activity" data-report-section="agent-activity"><h2>Agent Activity</h2><p class="muted section-help">Responses count positive cumulative-usage deltas, including tool-driven or internal model cycles; they are not user-message counts. Cached input is included in Input and reasoning is included in Output.</p><h3>Daily Summary</h3><div class="table-wrap"><table><thead><tr><th>Date</th>"#.to_string();
    for label in [
        "Total",
        "Input",
        "Cached Input",
        "Output",
        "Reasoning",
        "Responses",
        "Root Tasks",
        "Subagents",
    ] {
        write!(html, "<th class=\"num\">{label}</th>").unwrap();
    }
    html.push_str("</tr></thead><tbody>");
    for (date, day) in &data.days {
        let [input, cache, _, output, reason, total] = day.total.tokens;
        write!(html, "<tr><td>{date}</td>").unwrap();
        for v in [
            total,
            input,
            cache,
            output,
            reason,
            day.total.responses as i64,
            day.roots.len() as i64,
            day.subs.len() as i64,
        ] {
            write!(html, "<td class=\"num\">{}</td>", number(v)).unwrap();
        }
        html.push_str("</tr>");
    }
    html.push_str("</tbody></table></div></section>");
    html
}
