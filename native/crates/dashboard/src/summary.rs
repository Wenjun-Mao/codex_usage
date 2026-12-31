use std::fmt::Write;
use usage_query::{Selection, Totals, Usage};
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

pub fn covered(value: String, missing: i64, tokens: i64) -> String {
    if tokens > 0 && missing == tokens {
        return "Unpriced".into();
    }
    if missing > 0 {
        return format!("{value} known");
    }
    value
}

pub fn fixed_cost_html(usd: f64, missing: i64, tokens: i64, places: usize) -> String {
    let mut value = format!("${usd:.places$}");
    if usd > 0. && value == format!("${:.places$}", 0.) {
        value = format!("<$0.{}1", "0".repeat(places - 1));
    }
    escape(&covered(value, missing, tokens))
}

pub fn cost_html(t: &Totals, places: usize) -> String {
    fixed_cost_html(t.usd, t.unpriced(), t.total(), places)
}

fn coverage(missing: i64, total: i64) -> String {
    let s = format!("{:.0}%", share((total - missing) as f64, total as f64));
    match s.as_str() {
        "100%" if missing > 0 => ">99%".into(),
        "0%" if missing < total => "<1%".into(),
        _ => s,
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
            covered(money(t.usd), t.unpriced(), total),
            format!("{} of tokens priced", coverage(t.unpriced(), total)),
        ),
        (
            "Codex Credits",
            covered(credits(t.credits), t.unknown_credits, total),
            format!(
                "{} of tokens credit-priced",
                coverage(t.unknown_credits, total)
            ),
        ),
        (
            "Cache Hit Share",
            format!("{:.1}%", share(cached as f64, input as f64)),
            format!("{} cached / {} input", number(cached), number(input)),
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
        write!(html,r#"<div class="kpi"><div class="kpi-label">{label}</div><strong class="kpi-value">{}</strong><div class="kpi-detail">{}</div></div>"#,escape(&value),escape(&detail)).unwrap();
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
