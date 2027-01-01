//! Retain one verified selection, not the individual events or any dynamic
//! allowance HTML. Navigation, elapsed deadlines and commands stay per-request.
use crate::{comparison, coverage, economics, summary, temporal};
use anyhow::{Context, Result};
use rusqlite::Connection;
use serde_json::Value;
use usage_account::Prices;
use usage_agent::ApiError;
use usage_metrics::{Filter, SpeedReport, SpeedSnapshot};
use usage_query::{Query, Selection, Usage, summarize};

pub struct Material {
    pub key: String,
    pub data: Usage,
    pub before: String,
    pub after: String,
    speed: SpeedSnapshot,
}

pub struct Presentation<'a> {
    pub compact: bool,
    pub project_group: Option<&'a Value>,
}

impl Material {
    pub fn read(
        db: &Connection,
        s: &Selection,
        prices: &Prices,
        status: &Value,
        key: String,
        scope: &str,
        presentation: Presentation<'_>,
    ) -> Result<Self> {
        let Presentation {
            compact,
            project_group,
        } = presentation;
        let filter = Filter {
            start_us: s.start_us,
            end_us: s.end_us,
            timezone: s.timezone,
            projects: &s.projects,
            transitions: s.transitions,
            theme: &s.theme,
            scope,
        };
        let coverage = coverage::projects(db, s, status)?;
        let partial = !coverage.headline.is_empty();
        let data = summarize(db, s, prices).context("prepare selected usage")?;
        let mut base = Query::new();
        base.insert("range".into(), vec![s.kind.clone()]);
        let speed =
            SpeedSnapshot::read(db, &filter, &base, s.today).context("prepare output speed")?;
        let overview = speed.report()?;
        let mut before = String::from(comparison::SELECTOR);
        before += &coverage.headline;
        before += &summary::kpis(&data, s, partial);
        before += &coverage::moves(db, s)?;
        let mut after = crate::trend::trend(&data, s, partial, compact);
        after += &comparison::render(&data, &overview, &coverage, compact);
        after += &temporal::heatmap(&data, s.timezone, partial, compact)?;
        after += &economics::render(&data, compact, project_group)?;
        let image_filter = Filter {
            projects: s.image_projects(),
            ..filter
        };
        let images = usage_metrics::images(db, &image_filter, &status["image_backfill"])
            .context("prepare image summary")?;
        after += &images.0;
        let (audio, _) =
            usage_metrics::audio(db, &image_filter).context("prepare audio summary")?;
        after += &audio;
        after += &summary::activity(&data);
        after.push_str("<!-- observed-speed -->");
        Ok(Self {
            key,
            data,
            before,
            after,
            speed,
        })
    }

    pub fn speed(&self, query: &Query, machine_view: bool) -> Result<SpeedReport> {
        let report = if machine_view {
            self.speed
                .navigate_web(query, self.data.all.models.keys().map(String::as_str))
        } else {
            self.speed.navigate(query)
        };
        Ok(report.map_err(|_| ApiError::bad_request("Invalid speed navigation"))?)
    }
    pub fn reusable(&self) -> bool {
        self.data.all.total.responses <= 250_000
            && self.before.len() + self.after.len() <= 16 * 1024 * 1024
    }
}

const WEB_CSS: &str = concat!(
    include_str!("../styles/project-group.css"),
    r#"
    .speed-range-summary h3 { margin: 0; font-size: 14px; }
    .speed-range-summary p,.speed-range-summary ul { margin-block: 4px; }
    .speed-range-summary ul { padding-inline-start: 20px; overflow-wrap: anywhere; }
    .speed-range-summary .speed-small { display: inline; }"#
);

pub fn document(
    theme: &str,
    status: &Value,
    selected: &Material,
    allowance: &str,
    breakdown: &str,
    speed: &str,
    machine_view: bool,
) -> String {
    let notice = coverage::warning(status);
    let web_css = if machine_view { WEB_CSS } else { "" };
    let mut html = format!(
        r#"<!doctype html>
<html lang="en" data-codex-theme="{theme}">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>Codex Usage Report</title>
  <style>
{}{web_css}
  </style>
</head>
<body>
  <main class="report-shell report-shell-embedded">
    {notice}<section id="report-usage" class="report-view report-view-usage" data-report-view="usage" aria-label="Usage">"#,
        crate::CSS
    );
    for piece in [
        &selected.before,
        allowance,
        &selected.after,
        breakdown,
        speed,
    ] {
        html.push_str(piece);
    }
    html.push_str("</section>\n  </main>\n</body>\n</html>");
    html
}
