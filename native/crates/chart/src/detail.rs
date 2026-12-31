use crate::calendar::{seconds, stamp};
use crate::navigation::Navigation;
use anyhow::{Result, ensure};
use rusqlite::Connection;
use serde_json::Value;
use std::fmt::Write;
use usage_account::Account;
use usage_query::{Selection, Totals, Usage, summarize_interval};
use usage_view::{decimal, escape, number};

pub struct Row<'a> {
    pub project: &'a str,
    pub label: &'a str,
    pub model: &'a str,
    pub hour: &'a str,
    pub total: &'a Totals,
}

pub fn project_rows(data: &Usage) -> impl Iterator<Item = Row<'_>> {
    data.projects.iter().flat_map(|(project, g)| {
        g.models.iter().map(move |(model, m)| Row {
            project,
            label: &g.label,
            model,
            hour: "Selected calendar total",
            total: &m.total,
        })
    })
}

pub struct Calibration {
    denominator: Option<f64>,
    explanation: String,
}
impl Calibration {
    fn unavailable(reason: &str) -> Self {
        Self {
            denominator: None,
            explanation: format!("Estimated percentage-point contributions unavailable: {reason}."),
        }
    }
    pub fn calendar() -> Self {
        Self::unavailable(
            "calendar membership differs from capture-causal (origin, capture] evidence",
        )
    }
}

pub fn table<'a>(
    nav: &mut Navigation,
    selected: &Usage,
    rows: impl IntoIterator<Item = Row<'a>>,
    fit: &Calibration,
) -> String {
    let mut out = format!(
        r#"<p class="ub-note">{}</p><div class="table-wrap"><table><thead><tr><th>Project</th><th>Model</th><th>UTC occurrence</th><th>Tokens</th><th>API-equivalent cost</th><th>Estimated credits</th><th>Included contribution</th></tr></thead><tbody>"#,
        escape(&fit.explanation)
    );
    for row in rows {
        let t = row.total;
        let label = if selected.projects.contains_key(row.project) {
            nav.project(row.project, row.label)
        } else {
            escape(row.label) + " · No selected-range usage"
        };
        let api = crate::amount::Coverage::of(t, "cost");
        let mut cost = if api.unavailable() {
            api.label(String::new())
        } else {
            escape(&usage_view::money(t.usd))
        };
        if t.unknown_usd > 0 {
            write!(cost, " + unknown ({} tokens)", number(t.unknown_usd)).unwrap();
        }
        if t.excluded > 0 {
            write!(cost, "; API-excluded review tokens {}", number(t.excluded)).unwrap();
        }
        let cr = crate::amount::Coverage::of(t, "credits");
        let mut credits = if cr.unavailable() {
            cr.label(String::new())
        } else {
            escape(&decimal(t.credits, 2, false))
        };
        if t.unknown_credits > 0 {
            write!(credits, " + unknown ({} tokens)", number(t.unknown_credits)).unwrap();
        }
        let pp = fit.denominator.filter(|_| !api.incomplete()).map_or_else(
            || "Unavailable".into(),
            |d| {
                format!(
                    "{} pp estimated",
                    escape(&decimal(100. * t.usd / d, 2, true))
                )
            },
        );
        write!(out,r#"<tr><td>{label}</td><td>{}</td><td>{}</td><td>{}</td><td>{cost}</td><td>{credits}</td><td>{pp}</td></tr>"#,escape(row.model),escape(row.hour),number(t.total())).unwrap();
    }
    out + "</tbody></table></div>"
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

fn calibration(
    window: &Value,
    report: &Value,
    total: &Totals,
    complete: bool,
    start: f64,
    end: f64,
) -> Calibration {
    let reason = if !complete {
        "incomplete local coverage"
    } else if window["ambiguous"] == true {
        "ambiguous weekly portion"
    } else if total.unknown_usd != 0 {
        "unknown interval cost"
    } else if window["full_at"].as_f64().is_some_and(|t| end >= t) {
        "full-meter / credit-funded cutoff"
    } else {
        ""
    };
    if !reason.is_empty() {
        return Calibration::unavailable(reason);
    }
    for series in report["paces"].as_array().into_iter().flatten() {
        for pace in series.as_array().into_iter().flatten() {
            let r = &pace["reference"];
            let Some(value) = r["value"].as_f64().filter(|&v| v > 0.) else {
                continue;
            };
            if pace["method"] == "calibrated cost"
                && pace["limit_id"] == window["limit_id"]
                && pace["duration_minutes"] == window["duration_minutes"]
                && pace["anchor"].as_f64() == Some(end)
                && pace["span_seconds"].as_f64() == Some(end - start)
                && r["plan"] == window["plan"]
                && stamp(text(&r["available_at"])).is_ok_and(|t| seconds(t) <= end)
                && pace["cost"].as_f64().is_some_and(|cost| {
                    (cost - total.usd).abs() <= 1e-12 * cost.abs().max(total.usd.abs()).max(1.)
                })
            {
                let kind = if r["previous"] == true {
                    "Previous window"
                } else {
                    "Current window retrospective fit"
                };
                return Calibration {
                    denominator: Some(value),
                    explanation: format!(
                        "Capture-causal retrospective contributions; {}; {kind}; reference through {}, available at {}. Not exact quota attribution.",
                        text(&r["confidence"]),
                        text(&r["end"]),
                        text(&r["available_at"])
                    ),
                };
            }
        }
    }
    Calibration::unavailable("no capture-causal calibration for this exact interval")
}

pub fn audit(
    db: &Connection,
    s: &Selection,
    selected: &Usage,
    account: &Account,
    complete: bool,
    nav: &mut Navigation,
    window: &Value,
) -> Result<String> {
    let start = stamp(text(&window["start"]))?;
    let end = stamp(text(&window["end"]))?;
    ensure!(start <= end, "invalid observed interval");
    // Shift SQL bounds alone to turn [a,b) into (a,b]. Preserve the
    // original evidence instants for matching the retrospective pace.
    let mut scope = s.clone();
    scope.start_us = Some(start + 1);
    scope.end_us = Some(end + 1);
    let historic = summarize_interval(db, &scope, account.prices(), true)?;
    let fit = calibration(
        window,
        account.report(),
        &historic.all.total,
        complete,
        seconds(start),
        seconds(end),
    );
    let accounting = if s.projects.is_empty() {
        "Captured local usage is not proof of complete account workload."
    } else {
        "Usage follows global project selection."
    };
    let plan = match text(&window["plan"]) {
        "" => "plan unavailable",
        p => p,
    };
    let context = format!(
        "{} to {} | {} / {plan} | {} | observed continuity fragment, not a complete reset cycle",
        text(&window["start"]),
        text(&window["end"]),
        text(&window["limit_id"]),
        text(&window["boundary"])
    );
    Ok(format!(
        r#"<details><summary>Scope and continuity evidence</summary><p class="ub-note">{accounting} Language tokens include cached input and included reviews. Dedicated codex-auto-review approval checks are free for ChatGPT subscription use after the October 6 announcement: zero estimated credits, with tokens retained and API-excluded. Earlier review pricing remains unknown. API-equivalent dollars are not subscription charges. Images remain separate. Account overlays are account-wide, never project-filtered. Empty/future spans are unobserved, not measured zero workload. Calendar membership [start, end).</p><p class="ub-note">{}</p><p class="ub-note">{}</p></details><details open><summary>Capture-causal interval inspection, not calendar totals</summary>{}</details>"#,
        escape(text(&account.evidence()["reason"])),
        escape(&context),
        table(nav, selected, project_rows(&historic), &fit)
    ))
}
