use std::fmt::Write;
use usage_metrics::SpeedReport;
use usage_query::{Totals, Usage, categories};
use usage_view::{credits, escape, model_order, number};

pub fn folded(table: String) -> String {
    format!(
        r#"<details class="token-accounting"><summary>Token Accounting</summary><p class="muted token-accounting-help">Cache Write (reported) is taken from the selected ledger exactly as Codex reported it; it is never inferred from cache reads or reconstructed during report rendering.</p>{table}</details>"#
    )
}

fn row(html: &mut String, label: &str, t: &Totals, roles: Option<&[Totals; 2]>) {
    let [input, cached, write, output, _, total] = t.tokens;
    write!(
        html,
        "<tr><td>{}</td><td class=\"num\">{}</td>",
        escape(label),
        number(total)
    )
    .unwrap();
    if let Some(roles) = roles {
        for r in roles {
            write!(html, "<td class=\"num\">{}</td>", number(r.total())).unwrap();
        }
    }
    for value in [
        number(input),
        number(cached),
        number(write),
        number(output),
        crate::summary::cost_html(t, 4),
        escape(&crate::summary::covered(
            credits(t.credits),
            t.unknown_credits,
            total,
        )),
        number(t.unpriced()),
        number(t.unknown_credits),
    ] {
        write!(html, "<td class=\"num\">{value}</td>").unwrap();
    }
    html.push_str("</tr>");
}

pub fn aggregate(kind: &str, data: &Usage, partial: bool) -> String {
    let mut html = format!(
        "<section class=\"report-table-section\" data-report-section=\"{}-details\"><h3>{kind} Details</h3>",
        kind.to_lowercase()
    );
    if data.days.is_empty() {
        let empty = if partial {
            "No verified usage."
        } else {
            "No usage found."
        };
        return format!("{html}<p class=\"muted\">{empty}</p></section>");
    }
    html.push_str(
        r#"<div class="table-wrap"><table><thead><tr><th>Label</th><th class="num">Total</th>"#,
    );
    if kind == "Project" {
        html.push_str(r#"<th class="num">Root Tokens</th><th class="num">Subagent Tokens</th>"#);
    }
    for header in [
        "Input",
        "Cache Read",
        "Cache Write (reported)",
        "Output",
        "API Cost",
        "Codex Credits",
        "API Excl.",
        "No Credit Rate",
    ] {
        write!(html, "<th class=\"num\">{header}</th>").unwrap();
    }
    html.push_str("</tr></thead><tbody>");
    match kind {
        "Project" => {
            for (_, g) in data.by_tokens() {
                row(&mut html, &g.label, &g.total, Some(&g.roles));
            }
        }
        "Hourly" => {
            for (date, day) in &data.days {
                for (hour, t) in &day.hours {
                    row(&mut html, &format!("{date} {hour:02}:00"), t, None);
                }
            }
        }
        _ => {
            for (date, day) in &data.days {
                row(&mut html, &date.to_string(), &day.total, None);
            }
        }
    }
    html.push_str("</tbody></table></div></section>");
    html
}

fn partial(amount: f64, missing: i64, tokens: i64, usd: bool) -> String {
    if tokens > 0 && missing >= tokens {
        return "<span aria-label=\"No published rate\">&mdash;</span>".into();
    }
    let n = if usd { 6 } else { 2 };
    let prefix = if usd { "$" } else { "" };
    let raw = format!("{amount:.n$}");
    let (whole, frac) = raw.split_once('.').unwrap();
    let value = if amount > 0. && whole == "0" && frac.bytes().all(|b| b == b'0') {
        format!("&lt;0.{}1", "0".repeat(n - 1))
    } else {
        format!("{}.{}", number(whole), frac)
    };
    let more = if missing > 0 {
        " <span class=\"model-partial\">partial</span>"
    } else {
        ""
    };
    format!("{prefix}{value}{more}")
}

pub fn models(data: &Usage, speed: &SpeedReport, incomplete: bool) -> String {
    let mut s = String::from(
        r#"<section class="report-table-section" data-report-section="model-details">"#,
    );
    if data.all.models.is_empty() {
        let msg = if incomplete {
            "No verified usage."
        } else {
            "No usage found."
        };
        return format!("{s}<h3>Model Details</h3><p class=\"muted\">{msg}</p></section>");
    }
    s.push_str(r#"<h3 id="model-details-heading">Model Details</h3><p class="muted model-details-help">Open a model for token categories and estimated prices. Input includes cached input, regular input, and reported cache writes; Total includes Input and Output. Category prices sum event valuations at their effective rates. Credit estimates use Standard rates; Fast usage cannot be identified in this ledger.</p><div class="table-wrap"><table class="model-details-table" aria-labelledby="model-details-heading"><thead><tr><th scope="col">Model</th>"#);
    for head in [
        "Tokens",
        "API Cost",
        "Est. Credits",
        "API Excl.",
        "No Credit Rate",
        "Output tok/s",
    ] {
        write!(s, "<th scope=\"col\" class=\"num\">{head}</th>").unwrap();
    }
    s.push_str("</tr></thead><tbody>");
    let mut ordered = data.models();
    ordered.sort_by_cached_key(|(name, _)| model_order(name));
    for (model, group) in ordered {
        let name = escape(model);
        let t = &group.total;
        write!(s,r#"<tr class="model-summary-row"><th scope="row">{name}</th><td class="num">{}</td><td class="num">{}</td><td class="num">{}</td><td class="num">{}</td><td class="num">{}</td><td class="num">{}</td></tr>"#,
            number(t.total()),partial(t.usd,t.unpriced(),t.total(),true),partial(t.credits,t.unknown_credits,t.total(),false),number(t.unpriced()),number(t.unknown_credits),speed.summary(model)).unwrap();
        write!(s,r#"<tr class="model-breakdown-row"><td colspan="7"><details class="model-breakdown"><summary>Token and price breakdown for {name}</summary><div class="table-wrap"><table aria-label="Token and price categories for {name}"><thead><tr><th scope="col">Category</th><th scope="col" class="num">Tokens</th><th scope="col" class="num">API Cost</th><th scope="col" class="num">Est. Credits</th></tr></thead><tbody>"#).unwrap();
        for item in categories(t) {
            let num = item["tokens"].as_i64().unwrap();
            write!(s,r#"<tr><th scope="row">{}</th><td class="num">{}</td><td class="num">{}</td><td class="num">{}</td></tr>"#,
                item["category"].as_str().unwrap(),number(num),
                partial(item["api_cost_usd"].as_f64().unwrap(),item["api_unpriced_tokens"].as_i64().unwrap(),num,true),
                partial(item["estimated_standard_credits"].as_f64().unwrap(),item["credit_unpriced_tokens"].as_i64().unwrap(),num,false)).unwrap();
        }
        s.push_str("</tbody></table></div><p class=\"muted\">Cached, regular, and reported cache-write input add to Input. Input and Output add to Total. Cache-write credits are the ordinary input contribution, not a separate surcharge. &ldquo;Partial&rdquo; excludes tokens without a published rate; &ldquo;&mdash;&rdquo; means no rate is available.</p></details></td></tr>");
    }
    s.push_str("</tbody></table></div></section>");
    s
}
