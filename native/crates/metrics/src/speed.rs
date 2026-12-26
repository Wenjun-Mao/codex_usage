mod calendar;
mod chart;
mod marks;
mod query;
mod summary;

use crate::{Filter, speed_status};
use anyhow::Result;
use calendar::Nav;
use chrono::{Datelike, Days, NaiveDate, Utc};
use chrono_tz::Tz;
use query::Data;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use usage_query::Query;
use usage_view::{escape, number, uri};

pub struct SpeedReport {
    pub html: String,
    pub navigation: Value,
    /// HTML cells keyed by the raw ledger model key.
    pub summaries: BTreeMap<String, String>,
}

impl SpeedReport {
    pub fn summary(&self, model: &str) -> &str {
        self.summaries
            .get(model)
            .map(String::as_str)
            .unwrap_or(UNAVAILABLE)
    }
}
const UNAVAILABLE: &str = r#"<span title="Fewer than five eligible responses">Unavailable</span>"#;

pub fn speed(db: &Connection, filter: &Filter, query: &Query) -> Result<(String, Value)> {
    let report = speed_report(db, filter, query)?;
    Ok((report.html, report.navigation))
}

pub fn speed_report(db: &Connection, filter: &Filter, query: &Query) -> Result<SpeedReport> {
    speed_report_at(
        db,
        filter,
        query,
        Utc::now().with_timezone(&filter.timezone).date_naive(),
    )
}

/// Pass Selection::today to keep the all-time calendar on the caller's clock.
pub fn speed_report_at(
    db: &Connection,
    filter: &Filter,
    query: &Query,
    today: NaiveDate,
) -> Result<SpeedReport> {
    SpeedSnapshot::read(db, filter, query, today)?.report()
}

/// Immutable, selection-specific aggregates. Retain only with the corresponding
/// pinned base report. A new ledger, usage or timing revision, or a different
/// selection requires a fresh read. No connection or task identities survive.
pub struct SpeedSnapshot {
    initial: Nav,
    timezone: Tz,
    status: Value,
    data: Data,
}

impl SpeedSnapshot {
    pub fn read(db: &Connection, filter: &Filter, query: &Query, today: NaiveDate) -> Result<Self> {
        Ok(Self {
            initial: Nav::new(db, filter, query, today)?,
            timezone: filter.timezone,
            status: speed_status(db)?,
            data: query::aggregate(db, filter)?,
        })
    }

    pub fn report(&self) -> Result<SpeedReport> {
        self.render(&self.initial, None)
    }

    /// Only the three speed_* controls apply. Global filters are frozen.
    pub fn navigate(&self, controls: &Query) -> Result<SpeedReport> {
        self.render(&self.initial.page(controls)?, None)
    }

    /// The web host selects a machine before applying project/date filters.
    /// Supply the usage models from that same pinned selection, not the
    /// current hourly window or an independent read of the ledger.
    pub fn navigate_web<'a>(
        &self,
        controls: &Query,
        usage_models: impl IntoIterator<Item = &'a str>,
    ) -> Result<SpeedReport> {
        let nav = self.initial.page(controls)?;
        let range = summary::selected(&self.data, usage_models);
        self.render(&nav, Some(&range))
    }

    fn render(&self, nav: &Nav, web_summary: Option<&str>) -> Result<SpeedReport> {
        let summaries = self
            .data
            .models
            .iter()
            .map(|(model, series)| {
                let html = series
                    .summary
                    .as_ref()
                    .map(|stats| summary::median(stats, ""))
                    .unwrap_or_else(|| UNAVAILABLE.into());
                (model.clone(), html)
            })
            .collect();
        Ok(SpeedReport {
            html: render(&self.data, nav, &self.status, self.timezone, web_summary),
            navigation: serde_json::to_value(nav)?,
            summaries,
        })
    }
}

fn command(nav: &Nav, mode: &str, window: Option<NaiveDate>, label: &str) -> String {
    let args = json!({"scope":nav.scope,"granularity":mode,"windowStart":window.unwrap_or(nav.window_start)});
    let active = if mode == nav.granularity && window.is_none() {
        r#" aria-current="true""#
    } else {
        ""
    };
    format!(
        r#"<a href="{}"{active}>{label}</a>"#,
        uri("navigateSpeed", &args)
    )
}

fn date_label(a: NaiveDate, b: NaiveDate) -> String {
    let mut text = a.format("%b %-d").to_string();
    if a != b {
        if a.year() != b.year() {
            text.push_str(&format!(", {}", a.year()));
        }
        text.push_str(&format!(" - {}", b.format("%b %-d")));
    }
    format!("{text}, {}", b.year())
}

fn hourly(data: &Data, nav: &Nav, tz: Tz, full: &str, days: &str) -> String {
    if nav.granularity != "hourly" {
        return String::new();
    }
    let latest = nav.min_date.max(nav.max_date - Days::new(6));
    let link = |window: Option<NaiveDate>, label: &str| match window {
        Some(d) => command(nav, "hourly", Some(d), label),
        None => format!(r#"<span aria-disabled="true">{label}</span>"#),
    };
    let controls = link(nav.previous, "Previous")
        + &link(nav.next, "Next")
        + &link(
            (nav.window_start != latest).then_some(latest),
            "Latest week",
        );
    let n = (nav.window_end - nav.window_start).num_days() as usize + 1;
    let overview = if nav.days() > n {
        let (plot, _) = chart::plot(data, nav, tz, true);
        format!(
            r#"<div class="speed-overview"><div class="speed-overview-label">Daily overview &middot; {full}</div>{plot}<div class="speed-overview-dates"><span>{}</span><span>{}</span></div></div>"#,
            nav.min_date, nav.max_date
        )
    } else {
        String::new()
    };
    format!(
        r#"{overview}<div class="speed-window"><div><strong>{} to {}</strong><small>Hourly detail &middot; {n} of {days}</small></div><nav aria-label="Hourly window">{controls}</nav></div>"#,
        nav.window_start, nav.window_end
    )
}

fn render(data: &Data, nav: &Nav, status: &Value, tz: Tz, web_summary: Option<&str>) -> String {
    let (mut chart, rows) = chart::plot(data, nav, tz, false);
    let legend = data
        .models
        .iter()
        .map(|(m, _)| marks::legend(m))
        .collect::<String>();
    let full = date_label(nav.min_date, nav.max_date);
    let days = format!(
        "{} {}",
        nav.days(),
        if nav.days() == 1 { "day" } else { "days" }
    );
    let window = hourly(data, nav, tz, &full, &days);
    let modes = command(nav, "daily", None, "Daily") + &command(nav, "hourly", None, "Hourly");
    let exclusions = if data.reasons.is_empty() {
        "None".into()
    } else {
        data.reasons
            .iter()
            .map(|(r, n)| format!("{}: {n}", escape(&r.replace('_', " "))))
            .collect::<Vec<_>>()
            .join("; ")
    };
    let (summary, coverage) = if let Some(summary) = web_summary {
        if rows.is_empty() {
            let bucket = if nav.granularity == "hourly" {
                "hour"
            } else {
                "day"
            };
            chart = format!(
                r#"<div class="speed-empty">No points in the displayed window. Each model needs five eligible responses in the same {bucket} to plot a point.</div>"#
            );
        }
        (summary, "Selected machine view timing coverage")
    } else {
        ("", "Account-wide timing history")
    };
    let empty = if web_summary.is_none() && rows.is_empty() {
        r#"<p class="muted">No buckets with at least five eligible responses. Missing timing is not missing usage.</p>"#
    } else {
        ""
    };
    let get = |k: &str| status[k].as_u64().unwrap_or(0);
    let (complete, pending, unmeasurable) = (get("complete"), get("pending"), get("unmeasurable"));
    let checked = number(complete + unmeasurable);
    let waiting = number(pending);
    let mut html = format!(
        r#"<section class="section observed-speed" aria-labelledby="observed-speed-heading"><div class="speed-heading"><h2 id="observed-speed-heading">Observed Output Speed</h2><nav class="speed-modes" aria-label="Speed granularity">{modes}</nav></div><div class="speed-scope">{full} &middot; {days}</div>{summary}<div class="speed-legend">{legend}</div>{window}{chart}<div class="speed-progress">{coverage}: {checked} sources checked &middot; {waiting} pending</div>{empty}"#
    );
    html.push_str(&format!(r#"<details class="speed-evidence"><summary>Timing evidence and coverage</summary><p>{complete} measured sources; {pending} pending; {unmeasurable} unmeasurable. "#));
    html.push_str(concat!(
        "Client-observed output-phase tokens per second, including reasoning once. Not server decode speed or task throughput. ",
        "Efforts are pooled; client, workload, routing and unknown service tier can affect results. ",
        "Responses need at least 500 output tokens and 10 ms per timed model item. ",
        "The middle 50% shows variation, not a confidence interval. ",
        "Buckets with 5-19 responses are small samples; fewer than five leaves a gap.</p>"
    ));
    html + &format!(
        r#"<p>Exclusions: {exclusions}.</p><div class="table-wrap"><table><thead><tr><th>Model</th><th>Local bucket (offset)</th><th>tok/s</th><th>Middle 50%</th><th>Responses</th><th>Tasks</th><th>Sources</th></tr></thead><tbody>{rows}</tbody></table></div></details></section>"#
    )
}
