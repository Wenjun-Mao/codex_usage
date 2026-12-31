//! One interactive stack per calendar bucket. The metric switch changes scale
//! locally, without a script or a second copy of the data.
use crate::{
    summary::{covered, fixed_cost_html, share},
    tables,
    temporal::{detail, empty, no_data},
};
use chrono::{Datelike, Days, Months, NaiveDate, Offset, Timelike};
use std::{collections::BTreeMap, fmt::Write};
use usage_query::{CostSum, Measure, RoleSplit, Selection, Usage, calendar_label};
use usage_view::{escape, number};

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

#[derive(Default)]
struct Bar {
    label: String,
    title: String,
    cost: CostSum,
    tokens: i64,
    unpriced: i64,
    roles: RoleSplit,
}

fn hourly(data: &Usage, s: &Selection) -> Vec<Bar> {
    let Some(date) = s.start else {
        return Vec::new();
    };
    let mut slots = BTreeMap::<(u32, i32), RoleSplit>::new();
    if let (Some(start), Some(end)) = (s.start_us, s.end_us) {
        for instant in (start..end).step_by(3_600_000_000) {
            if let Some(utc) = chrono::DateTime::from_timestamp_micros(instant) {
                let t = utc.with_timezone(&s.timezone);
                slots
                    .entry((t.hour(), t.offset().fix().local_minus_utc()))
                    .or_default();
            }
        }
    }
    if let Some(day) = data.days.get(&date) {
        slots.extend(day.hourly_roles.iter().map(|(&k, &v)| (k, v)));
    }
    let mut rows = slots.into_iter().collect::<Vec<_>>();
    rows.sort_by_key(|&((hour, offset), _)| (hour as i64) * 3600 - i64::from(offset));
    rows.into_iter()
        .map(|((h, offset), roles)| {
            let mut cost = CostSum::default();
            for r in roles {
                cost.add(r.usd);
            }
            let zone = chrono::FixedOffset::east_opt(offset).unwrap();
            Bar {
                label: format!("{h:02}"),
                title: format!("{date} {h:02}:00 UTC{zone}"),
                cost,
                tokens: roles[0].tokens + roles[1].tokens,
                unpriced: roles[0].unpriced + roles[1].unpriced,
                roles,
            }
        })
        .collect()
}

fn calendar(data: &Usage, grain: &str) -> Vec<Bar> {
    let mut buckets = BTreeMap::<NaiveDate, Bar>::new();
    for (&day, d) in &data.days {
        let key = match grain {
            "week" => day
                .checked_sub_days(Days::new(day.weekday().num_days_from_monday().into()))
                .unwrap_or(day),
            "month" => day.with_day(1).unwrap_or(day),
            _ => day,
        };
        let b = buckets.entry(key).or_default();
        b.cost.add(d.total.usd);
        b.tokens += d.total.total();
        b.unpriced += d.total.unpriced();
        for (all, t) in b.roles.iter_mut().zip(d.roles) {
            all.tokens += t.tokens;
            all.usd += t.usd;
            all.unpriced += t.unpriced;
        }
    }
    buckets
        .into_iter()
        .map(|(day, mut b)| {
            (b.label, b.title) = match grain {
                "week" => (
                    day.format("%b %-d").to_string(),
                    calendar_label(day, day.checked_add_days(Days::new(6)).unwrap_or(day)),
                ),
                "month" => (
                    day.format("%b %Y").to_string(),
                    calendar_label(
                        day,
                        day.checked_add_months(Months::new(1))
                            .and_then(|d| d.pred_opt())
                            .unwrap_or(day),
                    ),
                ),
                _ => (day.format("%m/%d").to_string(), day.to_string()),
            };
            b
        })
        .collect()
}

fn role(m: Measure) -> String {
    if m.tokens == 0 {
        return "No usage".into();
    }
    format!(
        "{} · {} tokens",
        fixed_cost_html(m.usd, m.unpriced, m.tokens, 4),
        number(m.tokens)
    )
}

fn bars(data: &Usage, s: &Selection, grain: &str, partial: bool, compact: bool) -> String {
    let (width, name) = match grain {
        "hour" => (24, "Hourly"),
        "week" => (64, "Weekly"),
        "month" => (72, "Monthly"),
        _ => (42, "Daily"),
    };
    let title = format!("{name} usage by task role");
    if data.days.is_empty() {
        return empty(&title, &no_data(partial, ""), compact);
    }
    let buckets = if grain == "hour" {
        hourly(data, s)
    } else {
        calendar(data, grain)
    };
    let n = buckets.len();
    let peak = buckets.iter().map(|b| b.cost.total()).fold(0., f64::max);
    let peak_tokens = buckets.iter().map(|b| b.tokens).max().unwrap_or_default();
    let all = &data.all.total;
    let cost_label = if all.unpriced() == all.total() {
        "Unpriced".into()
    } else {
        let basis = if all.unpriced() > 0 { " known" } else { "" };
        format!("{}{} max {grain}", fixed_cost_html(peak, 0, 0, 2), basis)
    };
    let mut html = format!(
        r#"<div class="daily-bar-chart temporal-{grain}" style="--bar-count: {n}; --bar-min-width: {width}px" role="group" aria-label="{title}"><div class="chart-max-label"><span class="for-cost">{cost_label}</span><span class="for-tokens">{} tokens max {grain}</span></div><div class="daily-bars">"#,
        number(peak_tokens)
    );
    for (idx, b) in buckets.into_iter().enumerate() {
        let usd = b.cost.total();
        let info = if b.tokens == 0 {
            if partial {
                "No verified usage".into()
            } else {
                "No usage".into()
            }
        } else {
            detail(usd, b.unpriced, b.tokens)
        };
        let amount = if b.tokens == 0 {
            String::new()
        } else {
            escape(&covered(usage_view::money(usd), b.unpriced, b.tokens))
        };
        let sub = b.roles[1];
        let root = role(b.roles[0]);
        let agent = role(sub);
        let (main, label) = (&b.title, &b.label);
        let tokens = if b.tokens == 0 {
            String::new()
        } else {
            number(b.tokens)
        };
        let attrs = if compact {
            format!(r#" data-cost="{amount}" data-tokens="{tokens}""#)
        } else {
            String::new()
        };
        let height = |v: f64, max| if v > 0. { share(v, max).max(0.5) } else { 0. };
        let scale = format!(
            "--cost-h:{:.5}%;--token-h:{:.5}%;--cost-sub:{:.5}%;--token-sub:{:.5}%",
            height(usd, peak),
            height(b.tokens as f64, peak_tokens as f64),
            share(sub.usd, usd),
            share(sub.tokens as f64, b.tokens as f64)
        );
        write!(html,r#"<span class="daily-bar-slot" style="--bar-index:{idx}"><span class="chart-bar-hit daily-bar-hit" tabindex="0" aria-label="{main}: {}" aria-description="Root tasks: {root}; Subagents: {agent}"><span class="daily-bar-fill"{attrs} style="{scale}"><i></i></span><span class="chart-tooltip" aria-hidden="true"><span class="chart-tooltip-main">{main}</span><span class="chart-tooltip-detail">{info}</span><span>Root tasks: {root}</span><span>Subagents: {agent}</span></span></span><span class="daily-bar-label{}">{label}</span></span>"#,info.replace(" | ",", "),classes(idx,n)).unwrap();
    }
    html.push_str("</div></div>");
    html
}

const KEY: &str = r#"<div class="role-key"><span>Root tasks</span><span>Subagents</span></div>"#;
pub fn trend(data: &Usage, s: &Selection, partial: bool, compact: bool) -> String {
    if matches!(s.kind.as_str(), "today" | "yesterday") {
        let chart = bars(data, s, "hour", partial, compact);
        return format!(
            r#"<section class="section" data-report-section="hourly-usage"><h2>Hourly usage</h2>{KEY}<div class="chart-scroll tooltip-chart-scroll">{chart}</div></section>"#
        );
    }
    let details = tables::folded(tables::aggregate("Daily", data, partial));
    let long = s.kind == "all"
        || s.start
            .zip(s.end)
            .is_some_and(|(a, b)| (b - a).num_days() >= 90);
    if !long {
        let daily = bars(data, s, "day", partial, compact);
        return format!(
            r#"<section class="section" data-report-section="daily-cost"><h2>Daily usage</h2>{KEY}<div class="chart-scroll tooltip-chart-scroll">{daily}</div>{details}</section>"#
        );
    }
    let week = bars(data, s, "week", partial, compact);
    let month = bars(data, s, "month", partial, compact);
    format!(
        r#"<section class="section all-history-cost-trend" data-report-section="daily-cost"><h2>Usage trend</h2>{KEY}<div class="cost-trend-interaction" role="radiogroup" aria-label="Usage trend period"><input class="cost-granularity-input" type="radio" name="cost-trend-granularity" id="cost-trend-week" value="week" aria-label="Group usage trend by week" checked><input class="cost-granularity-input" type="radio" name="cost-trend-granularity" id="cost-trend-month" value="month" aria-label="Group usage trend by month"><div class="cost-granularity-toolbar"><span class="cost-granularity-label">Group by</span><span class="cost-granularity-options"><label for="cost-trend-week">Week</label><label for="cost-trend-month">Month</label></span></div><div class="cost-trend-panels"><div class="cost-trend-panel cost-trend-week-panel"><div class="chart-scroll tooltip-chart-scroll">{week}</div></div><div class="cost-trend-panel cost-trend-month-panel"><div class="chart-scroll tooltip-chart-scroll">{month}</div></div></div></div>{details}</section>"#
    )
}
