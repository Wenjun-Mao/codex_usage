use super::{
    inspection::{currency, dates, details},
    navigation::{Navigation, PERIOD, count},
    time::{label, percent, short, values},
};
use anyhow::Result;
use chrono_tz::Tz;
use serde_json::Value;
use std::fmt::Write;
use usage_view::number;

fn range(p: &Value, tz: Tz) -> String {
    let opening = &p["reset_opening"];
    let closing = if p["reset_closure"].is_null() {
        &p["identity_closure"]
    } else {
        &p["reset_closure"]
    };
    let prefix = if opening.is_null() {
        "Captured from "
    } else {
        ""
    };
    let a = short(&p["start"], tz, opening["earliest"] != opening["latest"]);
    let b = if !closing.is_null() {
        short(&p["end"], tz, closing["earliest"] != closing["latest"])
    } else if p["current"] == true {
        "Current".into()
    } else {
        short(&p["observed_end"], tz, false)
    };
    format!("{prefix}{a} &ndash; {b}")
}
fn identity(p: &Value) -> String {
    format!(
        "{} · {}",
        label(&p["limit_id"], ""),
        label(&p["plan"], "Unknown plan")
    )
}
fn next(p: &Value, tz: Tz) -> String {
    if p["current"] == true && !p["next_reset"].is_null() {
        format!(" · Next reset {}", short(&p["next_reset"], tz, false))
    } else {
        String::new()
    }
}

fn periods(entries: &[Value], tz: Tz, nav: &Navigation) -> String {
    let mut html = format!(
        "<p class=\"allowance-history-count\">{} reset periods · Newest first</p>{}",
        entries.len(),
        nav.paging("period_page", entries.len(), PERIOD, "periods")
    );
    html.push_str(r#"<div class="table-scroll allowance-reset-scroll" tabindex="0" role="region" aria-label="Allowance reset periods"><table class="allowance-reset-periods"><thead><tr><th>Reset period</th><th>API-equivalent usage</th><th>Allowance used</th><th>100% allowance value (est.)</th><th aria-label="Period details"></th></tr></thead><tbody>"#);
    for (i, p) in entries
        .iter()
        .enumerate()
        .skip(nav.state.period_page * PERIOD)
        .take(PERIOD)
    {
        let missing = p["unpriced_tokens_max"].as_i64().unwrap_or_default();
        let partial = p["usage_usd_min"] != p["usage_usd_max"]
            || p["coverage_complete"] != true
            || missing != 0;
        let approx = if partial { "~" } else { "" };
        let title = format!(
            "Known local usage; boundary range {} to {}; up to {} unpriced tokens",
            currency(&p["usage_usd_min"]),
            currency(&p["usage_usd_max"]),
            number(missing)
        );
        let amount = if p["allowance_value"].is_null() {
            "Not enough data".into()
        } else {
            currency(&p["allowance_value"])
        };
        write!(html,"<tr class=\"allowance-reset-row\"><th scope=\"row\"><strong>{}</strong><small>{}{}</small></th><td title=\"{title}\">{approx}{}</td><td title=\"Last captured meter reading\">{}%</td><td title=\"{}\">{amount}</td><td>{}</td></tr>",
            range(p,tz),identity(p),next(p,tz),currency(&p["usage_usd"]),percent(p["allowance_used"].as_f64().unwrap_or_default()),label(&p["allowance_confidence"],""),nav.detail("periods",i as i32,"Details")).unwrap();
    }
    html.push_str("</tbody></table></div><p class=\"muted allowance-history-count\">Local API-equivalent usage, not a bill. ~ marks approximate timing or partial coverage.</p>");
    html
}
fn edge(b: &Value, tz: Tz) -> String {
    let prefix = if b["earliest"] == b["latest"] {
        ""
    } else {
        "by "
    };
    format!("{prefix}{}", short(&b["latest"], tz, false))
}
fn diagnostics(h: &Value, tz: Tz, nav: &Navigation) -> Result<String> {
    let uncertain = values(&h["uncertain"]);
    let cross = values(&h["cross_boundary_fit_indices"]).len();
    if uncertain.is_empty() && cross == 0 {
        return Ok(String::new());
    }
    let open = if nav.state.uncertain_page != 0
        || matches!(nav.state.kind.as_str(), "uncertain" | "cross")
    {
        " open"
    } else {
        ""
    };
    let size: usize = uncertain.iter().map(count).sum();
    let mut html = format!(
        "<details class=\"allowance-uncertain\"{open}><summary>Capture diagnostics ({size})</summary><p>{} fragments · Newest first · {cross} cross-boundary fits.</p>{}<ol class=\"allowance-history\">",
        uncertain.len(),
        nav.paging(
            "uncertain_page",
            uncertain.len(),
            PERIOD,
            "uncertain fragments"
        )
    );
    for (i, f) in uncertain
        .iter()
        .enumerate()
        .skip(nav.state.uncertain_page * PERIOD)
        .take(PERIOD)
    {
        let current = f["current"] == true;
        let a = &f["reset_opening"];
        let b = &f["reset_closure"];
        let status = if current {
            "Current"
        } else if !b.is_null() {
            "Reset"
        } else {
            "Partial"
        };
        let interval = if current || !a.is_null() || !b.is_null() {
            let start = if a.is_null() {
                "Start unknown".into()
            } else {
                edge(a, tz)
            };
            let end = if !b.is_null() {
                edge(b, tz)
            } else if current {
                "Now".into()
            } else {
                "End unknown".into()
            };
            format!("{start} – {end}")
        } else {
            dates(h, f, tz)?
        };
        write!(html,"<li class=\"allowance-history-item\"><div class=\"allowance-history-heading\"><span class=\"allowance-history-series\">{interval}</span><strong>{status}</strong></div><p class=\"allowance-history-meta\">{}{} · {}</p></li>",identity(f),next(f,tz),nav.detail("uncertain",i as i32,"Details")).unwrap();
    }
    html.push_str("</ol>");
    html.push_str(&nav.detail(
        "cross",
        -1,
        &format!("Uncertain / cross-boundary fits ({cross})"),
    ));
    html.push_str("</details>");
    Ok(html)
}
pub fn panel(data: Option<&Value>, tz: Tz, nav: &Navigation) -> Result<String> {
    let Some(data) = data else {
        return Ok(format!(
            "<p class=\"allowance-history-load\">{}</p>",
            nav.link(&nav.state, "Load allowance history")
        ));
    };
    let h = &data["reset_history"];
    if data["count"] == 0 {
        return Ok(format!(
            r#"<p class="allowance-history-count">0 observed periods · Newest first</p>{}<ol class="allowance-history" aria-label="Allowance period history"></ol>"#,
            nav.paging("period_page", 0, PERIOD, "periods")
        ));
    }
    let mut html = periods(values(&h["periods"]), tz, nav);
    html.push_str(&diagnostics(h, tz, nav)?);
    html.push_str(&details(data, tz, nav)?);
    Ok(html)
}
