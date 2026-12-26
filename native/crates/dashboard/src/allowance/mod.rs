//! Current account readings and paged, observation-backed allowance history.
mod balance;
mod history;
mod inspection;
mod navigation;
mod pace;
mod time;
mod weekly;

use anyhow::{Context, Result, ensure};
use navigation::{Navigation, State};
use serde_json::Value;
use std::fmt::Write;
use time::{duration, label, percent, reading, reset, series, values};
use usage_account::Account;
use usage_query::Selection;
use usage_view::escape;

// Raw meter attributes and inspection rows retain float precision, unlike
// the compact percent label. The source pads small exponents to two places.
fn meter_value(n: f64) -> String {
    let value = format!("{n:?}");
    if let Some((digits, exponent)) = value.split_once("e-") {
        return format!("{digits}e-{exponent:0>2}");
    }
    value
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Layout {
    Expanded,
    Companion,
    Shared,
}

fn buckets(data: &Value, s: &Selection, layout: Layout) -> Result<String> {
    let mut html = String::new();
    let status = &data["status"];
    let state = status["probe_status"].as_str().unwrap_or("unavailable");
    let latest = match state {
        "fresh" => "Current reading",
        "partial" => "Partially refreshed reading",
        _ => "Last known reading",
    };
    for (i, bucket) in values(&status["active_buckets"]).iter().enumerate() {
        let used = bucket["used_percent"]
            .as_f64()
            .context("missing allowance meter")?;
        ensure!(
            (0.0..=100.0).contains(&used),
            "allowance meter outside limits"
        );
        let remaining = 100. - used;
        let identity = format!(
            "{} · {}",
            label(&bucket["limit_id"], ""),
            duration(&bucket["duration_minutes"])
        );
        let observed = if bucket["timestamp"].as_str().is_none_or(str::is_empty) {
            &status["last_observed_at"]
        } else {
            &bucket["timestamp"]
        };
        let meter = format!(
            r#"<meter min="0" max="100" value="{}" aria-label="{identity} percentage remaining" aria-describedby="allowance-observation-{i}" aria-valuetext="{}% remaining"></meter>"#,
            meter_value(remaining),
            percent(remaining)
        );
        let paces = &data["paces"][i];
        let compact = layout != Layout::Expanded && values(&status["active_buckets"]).len() == 1;
        let summary = compact
            .then(|| weekly::summary(bucket, paces, state, s, remaining, &meter, layout))
            .flatten();
        let (track, end) = if let Some(row) = summary {
            write!(html, r#"<details class="allowance-bucket cu-week">{row}"#).unwrap();
            ("", "</details>")
        } else {
            html.push_str(r#"<div class="allowance-bucket">"#);
            (meter.as_str(), "</div>")
        };
        write!(html,r#"<div class="allowance-bucket-summary"><strong>{identity}</strong><span class="allowance-bucket-usage">{}% used · {}% remaining</span><span class="muted allowance-bucket-reset">Reset: {}</span></div>"#,
            percent(used),percent(remaining),reset(&bucket["resets_at"],s.timezone)).unwrap();
        write!(html,r#"{track}<p id="allowance-observation-{i}" class="muted allowance-observation">{latest} · {}</p>"#,
            reading(observed,s.timezone,false)).unwrap();
        if matches!(state, "partial" | "stale") {
            html.push_str(r#"<p class="muted allowance-warning">Reading outdated. <a href="command:codexUsage.captureNow">Capture usage</a> to refresh.</p>"#);
        }
        html.push_str(&pace::rows(paces, state, s));
        html.push_str(end);
    }
    if html.is_empty() {
        html.push_str("<p>No current quota reading is available.</p>");
    }
    Ok(html)
}

fn economics(data: &Value) -> String {
    let headline = &data["headline"];
    let previous = data["headline_previous"] == true;
    let window = if headline.is_null() {
        values(&data["windows"]).last().unwrap_or(&Value::Null)
    } else {
        headline
    };
    let confidence = label(&window["estimate"]["confidence"], "");
    let strong = matches!(confidence.as_str(), "High" | "Medium");
    let title = if previous {
        "Previous window"
    } else if headline.is_null() {
        "Latest window"
    } else if window["closure"] == "ongoing" {
        "Current · provisional"
    } else if strong {
        "Latest window · qualified"
    } else {
        "Latest window · provisional"
    };
    let active = values(&data["status"]["active_buckets"]);
    let multiple = active.is_empty()
        || active.iter().any(|b| {
            ["limit_id", "plan", "duration_minutes"]
                .iter()
                .any(|k| b[k] != window[k])
        });
    let mut html = format!(
        "<div class=\"allowance-economic\"><h3>{title}</h3><p class=\"allowance-value\">{}</p>",
        inspection::currency(&headline["estimate"]["value"])
    );
    if !window.is_null() {
        html.push_str("<p>");
        if headline.is_null() && multiple {
            write!(html, "{} · ", series(window)).unwrap();
        } else if previous || multiple {
            write!(html, "{}</p><p>", series(window)).unwrap();
        }
        let from = window["start"].as_str().unwrap_or("");
        let to = window["fit_end"]
            .as_str()
            .filter(|_| !headline.is_null())
            .or_else(|| window["end"].as_str())
            .unwrap_or("");
        let qualifier = if !headline.is_null() && (previous || strong) {
            format!(" · {confidence} confidence")
        } else {
            String::new()
        };
        write!(
            html,
            "Observed {}–{}{qualifier}</p>",
            escape(from.get(..10).unwrap_or("")),
            escape(to.get(..10).unwrap_or(""))
        )
        .unwrap();
    }
    if headline.is_null() {
        html.push_str("<p class=\"muted\">The latest window has no valid priced estimate.</p>");
    }
    html.push_str("</div>");
    html
}

pub fn render(
    account: &mut Account<'_>,
    s: &Selection,
    context: &str,
    state: Option<&Value>,
    mode: &str,
) -> Result<(String, Value)> {
    panel(account, s, context, state, mode, Layout::Expanded)
}

pub(super) fn panel(
    account: &mut Account<'_>,
    s: &Selection,
    context: &str,
    state: Option<&Value>,
    mode: &str,
    layout: Layout,
) -> Result<(String, Value)> {
    ensure!(
        matches!(mode, "deferred" | "eager" | "requested"),
        "unsupported history mode"
    );
    let deferred = mode == "deferred" && state.is_none();
    let selected = State::input(state)?;
    let open = if mode != "eager" || selected != State::default() {
        " open"
    } else {
        ""
    };
    let page = if deferred {
        None
    } else {
        Some(account.history(&serde_json::to_value(&selected)?)?)
    };
    let nav = Navigation::new(
        context,
        selected,
        page.as_ref().map(|p| &p["reset_history"]),
    )?;
    let data = account.report();
    let title = balance::heading(&data["status"]["credits"], s.timezone);
    let warning = if data["headline"]["coverage_complete"] == false {
        "<p class=\"muted allowance-warning\">Estimate uses incomplete history.</p>"
    } else {
        ""
    };
    let history = history::panel(page.as_ref(), s.timezone, &nav)?;
    let html = format!(
        r#"<section class="card plan-allowance" id="plan-allowance" aria-labelledby="plan-allowance-title"><div class="allowance-heading"><h2 id="plan-allowance-title">Plan Allowance</h2>{title}</div><p class="muted">Account-wide · unaffected by project and date filters.</p><div class="allowance-buckets">{}</div><h3>Observed API-equivalent value per 100% allowance</h3><div class="allowance-economics">{}</div>{warning}<details class="allowance-history-panel"{open}><summary>Allowance history</summary><!-- allowance-history:start -->{history}<!-- allowance-history:end -->{}</details></section>"#,
        buckets(data, s, layout)?,
        economics(data),
        balance::details(data, s.timezone)
    );
    Ok((html, nav.payload))
}
