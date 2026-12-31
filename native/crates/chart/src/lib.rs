//! Script-free Usage & Allowance Breakdown. The dashboard owns the read
//! transaction, document styles, and proof of prior action issuance.
mod amount;
mod axis;
mod balance;
mod calendar;
mod composition;
mod detail;
#[cfg(test)]
mod differential;
mod navigation;
mod overlay;
mod plot;
mod reduction;

use anyhow::{Result, ensure};
use calendar::{Bucket, Calendar, Span};
use chrono::Days;
use composition::{Composition, Ranking};
use detail::{Calibration, project_rows, table};
use navigation::{Navigation, State};
use rusqlite::Connection;
use serde_json::Value;
use std::fmt::Write;
use usage_account::Account;
use usage_query::{Selection, Usage, parse_date};
use usage_view::{compact, escape, number};

pub struct Presentation {
    pub complete: bool,
    pub compact: bool,
}

pub fn render(
    db: &Connection,
    s: &Selection,
    data: &Usage,
    account: &Account<'_>,
    presentation: Presentation,
    context: &str,
    issued_state: Option<&Value>,
) -> Result<(String, Value)> {
    ensure!(
        !db.is_autocommit(),
        "breakdown requires a pinned transaction"
    );
    let cal = Calendar::new(db, s, data, account)?;
    let state = State::resolve(s, &cal, data, issued_state)?;
    let windows = &account.evidence()["windows"];
    let buckets = if state.view == "time" || state.detail.starts_with("hour:") {
        cal.buckets(state.daily(), state.day)?
    } else {
        vec![]
    };
    state.validate_detail(&cal, &buckets, data, windows)?;
    let mut nav = Navigation::new(&state, context);
    let reason = account.evidence()["reason"].as_str().unwrap_or_default();
    let mut out = format!(
        r#"<section class="section usage-breakdown" data-scope="{}" data-calibration-status="{}" data-state="{}"><h2>Usage &amp; Allowance Breakdown</h2>"#,
        nav.scope,
        escape(reason),
        escape(&serde_json::to_string(&state)?)
    );
    out += &nav.controls();
    let complete = presentation.complete;
    let range = format!(
        r#"<p class="ub-note">Selected range: {} to {} · {} local baseline</p>"#,
        cal.first,
        cal.last,
        if complete { "Complete" } else { "Partial" }
    );
    let details = if presentation.compact {
        // A selection from a bar or a nested link must reveal its result,
        // including when the webview is recreated on navigation.
        let open = if state.detail.is_empty() { "" } else { " open" };
        Some(format!(
            r#"<details class="ub-details"{open}><summary>Details</summary>{range}"#
        ))
    } else {
        out += &range;
        None
    };
    if let Some(windows) = windows.as_object() {
        for key in windows.keys() {
            nav.audit(key);
        }
    }
    if let Some(key) = state.detail.strip_prefix("evidence:") {
        out += &detail::audit(db, s, data, account, complete, &mut nav, &windows[key])?;
    }
    let ranking = Ranking::new(data, &state.metric);
    if state.view == "time" {
        out += &time_view(
            &cal,
            &buckets,
            &mut nav,
            data,
            &ranking,
            account,
            details.as_deref(),
        )?;
    } else {
        out += &ranking.render(&mut nav, data);
        if let Some(open) = &details {
            out += open;
        }
    }
    let fit = Calibration::calendar();
    if state.detail == "other" {
        let members = project_rows(data).filter(|r| ranking.other.contains(r.project));
        out += "<h3>Other · every retained project</h3>";
        out += &table(&mut nav, data, members, &fit);
    }
    out += "<details><summary>All selected-range project/model values</summary>";
    out += &table(&mut nav, data, project_rows(data), &fit);
    let t = &data.all.total;
    write!(out,r#"</details><p class="ub-note">Selected range totals: {} tokens; {} known API-equivalent; {} unknown-price tokens; {} API-excluded review tokens; {} known estimated Standard credits; {} unknown-credit tokens. Estimates are not observed debits.</p>"#,
        escape(&compact(t.total() as f64,"tokens",true)),escape(&compact(t.usd,"cost",true)),number(t.unknown_usd),number(t.excluded),escape(&compact(t.credits,"credits",true)),number(t.unknown_credits)).unwrap();
    if presentation.compact {
        out += "</details>";
    }
    out += "</section>";
    Ok((
        out,
        nav.finish(&account.report()["status"], s.now.timestamp()),
    ))
}

fn pager(cal: &Calendar, nav: &mut Navigation) -> String {
    let state = nav.state;
    let (first, last) = cal.window(false, state.day);
    let mut out = format!(r#"<div class="ub-window"><strong>Hourly: {first} to {last}</strong>"#);
    for (label, enabled, day) in [
        (
            "Previous",
            first > cal.first,
            (last - Days::new(7)).max(cal.first),
        ),
        ("Next", last < cal.last, (last + Days::new(7)).min(cal.last)),
        ("Latest", last != cal.latest, cal.latest),
    ] {
        if enabled {
            out += &nav.link(
                label,
                State {
                    day,
                    detail: String::new(),
                    ..state.clone()
                },
            );
        } else {
            write!(out, r#"<span aria-disabled="true">{label}</span>"#).unwrap();
        }
    }
    out + "</div>"
}

fn time_view(
    cal: &Calendar,
    buckets: &[Bucket],
    nav: &mut Navigation,
    data: &Usage,
    ranking: &Ranking,
    account: &Account,
    details: Option<&str>,
) -> Result<String> {
    let state = nav.state;
    let daily = state.daily();
    let mut out = if daily {
        String::new()
    } else {
        pager(cal, nav)
    };
    if let Some(g) = data.projects.get(&state.project) {
        write!(
            out,
            r#"<p class="ub-note">Usage detail: {} · overlay remains account-wide</p>"#,
            escape(&g.label)
        )
        .unwrap();
        out += &nav.project("", "All projects");
    }
    let composition = Composition::new(state, buckets, data, ranking);
    if let (Some(start), Some(end)) = (buckets.first(), buckets.last()) {
        let domain = Span {
            start: start.bounds.start,
            end: end.bounds.end,
        };
        let layer =
            overlay::Layer::build(account, domain, cal.tz, &state.overlay, details.is_some())?;
        out += &plot::render(
            nav,
            buckets,
            domain,
            cal.tz,
            &composition,
            layer,
            details.is_some(),
        );
    } else {
        out += r#"<p class="ub-note">No local time occurrences in the selected window.</p>"#;
    }
    if let Some(open) = details {
        out += open;
    }
    if state.overlay != "none" {
        out += r#"<details><summary>Exact account readings by local day</summary><div class="ub-hour-labels">"#;
        let (first, last) = cal.window(daily, state.day);
        for day in first.iter_days().take_while(|&d| d <= last) {
            out += &nav.link(
                &day.to_string(),
                State {
                    detail: format!("readings:{day}"),
                    ..state.clone()
                },
            );
        }
        out += "</div></details>";
        if let Some(key) = state.detail.strip_prefix("readings:") {
            let span = Span::day(parse_date(key)?, cal.tz)?.clip(cal.bounds);
            write!(out, "<h3>Exact account readings · {key}</h3>").unwrap();
            out += &overlay::exact(account, span, &state.overlay)?;
        }
    }
    let name = if daily { "day" } else { "hour occurrence" };
    write!(
        out,
        r#"<details><summary>Inspect every {name}</summary><div class="ub-hour-labels">"#
    )
    .unwrap();
    for b in buckets {
        out += &nav.link(&format!("{} {}", b.day, b.label), plot::target(state, b));
    }
    out += "</div></details>";
    let fit = Calibration::calendar();
    if let Some((kind @ ("day" | "hour"), key)) = state.detail.split_once(':') {
        let rows = composition.rows.into_iter().filter(|r| {
            if kind == "hour" {
                r.hour == key
            } else {
                buckets
                    .iter()
                    .any(|b| b.day == state.day && b.key == r.hour)
            }
        });
        write!(out, "<h3>Exact detail · {}</h3>", escape(key)).unwrap();
        out += &table(nav, data, rows, &fit);
    } else if !daily {
        out += "<details><summary>Exact hourly project/model values</summary>";
        out += &table(nav, data, composition.rows, &fit);
        out += "</details>";
    }
    Ok(out)
}
