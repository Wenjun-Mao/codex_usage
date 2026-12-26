//! Local-calendar aggregation shares the exact selected daily/hourly facts.
use crate::tables;
use chrono::{Datelike, Days, Months, NaiveDate};
use std::{collections::BTreeMap, fmt::Write};
use usage_query::{CostSum, Selection, Usage, calendar_label};
use usage_view::{escape, number};

fn detail(usd: f64, tokens: i64) -> String {
    format!("${usd:.4} | {} tokens", number(tokens))
}

pub fn empty(title: &str, message: &str, compact: bool) -> String {
    if !compact {
        let (title, message) = (escape(title), escape(message));
        return format!(
            r#"<svg class="chart-svg" role="img" aria-label="{title}" viewBox="0 0 920 150" width="920" height="150" xmlns="http://www.w3.org/2000/svg"><title>{title}</title><text class="empty-chart" x="24" y="78">{message}</text></svg>"#
        );
    }
    format!(
        r#"<p class="empty-chart" title="{}">{}</p>"#,
        escape(title),
        escape(message)
    )
}

pub fn no_data(partial: bool, interval: &str) -> String {
    if partial {
        "No verified usage for this range.".into()
    } else {
        format!("No {interval}usage found for this range.")
    }
}

fn grid(data: &Usage, partial: bool, compact: bool) -> String {
    let title = "Hourly API-equivalent cost heatmap";
    if data.days.is_empty() {
        return empty(title, &no_data(partial, "hourly "), compact);
    }
    let max = data
        .days
        .values()
        .flat_map(|d| d.hours.values())
        .map(|h| h.usd)
        .fold(0., f64::max);
    if max == 0. {
        return empty(
            title,
            "No priced hourly cost is available for this range.",
            compact,
        );
    }
    let mut html = format!(
        r#"<div class="heatmap-grid" role="grid" aria-label="{title}"><span class="heatmap-corner" aria-hidden="true"></span>"#
    );
    for h in 0..24 {
        let label = if h % 3 == 0 {
            format!("{h:02}")
        } else {
            String::new()
        };
        write!(html,r#"<span class="heatmap-hour" role="columnheader" aria-label="{h:02}:00">{label}</span>"#).unwrap();
    }
    for (day, d) in &data.days {
        write!(
            html,
            r#"<span class="heatmap-day" role="rowheader">{}</span>"#,
            day.format("%m/%d")
        )
        .unwrap();
        for h in 0..24 {
            let total = d.hours.get(&h);
            let ratio = total.map_or(0., |t| t.usd / max);
            let bucket = if ratio <= 0. {
                0
            } else {
                ((ratio * 5. + 0.999) as u8).clamp(1, 5)
            };
            let info = total.map(|t| detail(t.usd, t.total())).unwrap_or_else(|| {
                if partial {
                    "No verified usage".into()
                } else {
                    "No usage".into()
                }
            });
            let main = format!("{day} {h:02}:00");
            write!(html,r#"<span class="heatmap-cell heat-cell heat-{bucket}" role="gridcell" tabindex="0" aria-label="{main}: {}"><span class="heatmap-tooltip" aria-hidden="true"><span class="heatmap-tooltip-main">{main}</span><span class="heatmap-tooltip-detail">{info}</span></span></span>"#,info.replace(" | ",", ")).unwrap();
        }
    }
    html.push_str("</div>");
    html
}

pub fn heatmap(data: &Usage, partial: bool, compact: bool) -> String {
    let grid = grid(data, partial, compact);
    let details = tables::folded(tables::aggregate("Hourly", data, partial));
    format!(
        r#"<section class="section" data-report-section="hourly-heatmap"><h2>Hourly Heatmap</h2><div class="chart-scroll heatmap-chart-scroll">{grid}</div>{details}</section>"#
    )
}

fn classes(idx: usize, n: usize) -> String {
    let mut s = String::new();
    for (k, name) in [(8, " tick-wide"), (5, " tick-medium"), (3, " tick-narrow")] {
        if n <= k
            || (0..k).any(|i| {
                (((i * (n - 1)) as f64 / (k - 1) as f64).round_ties_even() as usize) == idx
            })
        {
            s.push_str(name);
        }
    }
    s
}

fn bars(data: &Usage, grain: &str, partial: bool, compact: bool) -> String {
    let (width, name) = match grain {
        "week" => (64, "Weekly"),
        "month" => (72, "Monthly"),
        _ => (42, "Daily"),
    };
    let title = format!("{name} API-equivalent cost trend");
    let mut buckets: BTreeMap<NaiveDate, (CostSum, i64)> = BTreeMap::new();
    for (&day, d) in &data.days {
        let key = match grain {
            "week" => day
                .checked_sub_days(Days::new(day.weekday().num_days_from_monday().into()))
                .unwrap_or(day),
            "month" => day.with_day(1).unwrap_or(day),
            _ => day,
        };
        let (cost, tokens) = buckets.entry(key).or_default();
        cost.add(d.total.usd);
        *tokens += d.total.total();
    }
    if buckets.is_empty() {
        return empty(&title, &no_data(partial, "daily "), compact);
    }
    let max = buckets
        .values()
        .map(|(cost, _)| cost.total())
        .fold(0., f64::max);
    if max <= 0. {
        return empty(
            &title,
            "No priced daily cost is available for this range.",
            compact,
        );
    }
    let n = buckets.len();
    let mut html = format!(
        r#"<div class="daily-bar-chart temporal-{grain}" style="--bar-count: {n}; --bar-min-width: {width}px" role="img" aria-label="{title}"><div class="chart-max-label">${max:.2} max {grain}</div><div class="daily-bars">"#
    );
    for (idx, (day, (cost, tokens))) in buckets.iter().enumerate() {
        let (label, main) = match grain {
            "week" => (
                day.format("%b %-d").to_string(),
                calendar_label(*day, day.checked_add_days(Days::new(6)).unwrap_or(*day)),
            ),
            "month" => (
                day.format("%b %Y").to_string(),
                calendar_label(
                    *day,
                    day.checked_add_months(Months::new(1))
                        .and_then(|d| d.pred_opt())
                        .unwrap_or(*day),
                ),
            ),
            _ => (day.format("%m/%d").to_string(), day.to_string()),
        };
        let usd = cost.total();
        let pct = (usd / max * 100.).max(1.);
        let info = detail(usd, *tokens);
        let (slot, cost) = if compact {
            let value = escape(&usage_view::money(usd));
            (
                format!(r#" style="--bar-index:{idx}""#),
                format!(r#" data-cost="{value}""#),
            )
        } else {
            Default::default()
        };
        write!(html,r#"<span class="daily-bar-slot"{slot}><span class="chart-bar-hit daily-bar-hit" tabindex="0" aria-label="{main}: {}"><span class="daily-bar-fill"{cost} style="height: {pct:.2}%"></span><span class="chart-tooltip" aria-hidden="true"><span class="chart-tooltip-main">{main}</span><span class="chart-tooltip-detail">{info}</span></span></span><span class="daily-bar-label{}">{label}</span></span>"#,info.replace(" | ",", "),classes(idx,n)).unwrap();
    }
    html.push_str("</div></div>");
    html
}

pub fn trend(data: &Usage, s: &Selection, partial: bool, compact: bool) -> String {
    if matches!(s.kind.as_str(), "today" | "yesterday") {
        return String::new();
    }
    let details = tables::aggregate("Daily", data, partial);
    let long = s.kind == "all"
        || s.start
            .zip(s.end)
            .is_some_and(|(a, b)| (b - a).num_days() >= 90);
    if !long {
        let daily = bars(data, "day", partial, compact);
        return format!(
            r#"<section class="section" data-report-section="daily-cost"><h2>Daily Cost Trend</h2><div class="chart-scroll tooltip-chart-scroll">{daily}</div>{details}</section>"#
        );
    }
    let week = bars(data, "week", partial, compact);
    let month = bars(data, "month", partial, compact);
    format!(
        r#"<section class="section all-history-cost-trend" data-report-section="daily-cost"><h2>Cost Trend</h2><div class="cost-trend-interaction" role="radiogroup" aria-label="Cost trend period"><input class="cost-granularity-input" type="radio" name="cost-trend-granularity" id="cost-trend-week" value="week" aria-label="Group cost trend by week" checked><input class="cost-granularity-input" type="radio" name="cost-trend-granularity" id="cost-trend-month" value="month" aria-label="Group cost trend by month"><div class="cost-granularity-toolbar"><span class="cost-granularity-label">Group by</span><span class="cost-granularity-options"><label for="cost-trend-week">Week</label><label for="cost-trend-month">Month</label></span></div><div class="cost-trend-panels"><div class="cost-trend-panel cost-trend-week-panel"><div class="chart-scroll tooltip-chart-scroll">{week}</div></div><div class="cost-trend-panel cost-trend-month-panel"><div class="chart-scroll tooltip-chart-scroll">{month}</div></div></div></div>{details}</section>"#
    )
}
