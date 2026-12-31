//! Local-calendar aggregation shares the exact selected daily/hourly facts.
use crate::{summary::fixed_cost_html, tables};
use std::fmt::Write;
use usage_query::Usage;
use usage_view::{escape, number};

pub fn detail(usd: f64, missing: i64, tokens: i64) -> String {
    let amount = fixed_cost_html(usd, missing, tokens, 4);
    format!("{amount} | {} tokens", number(tokens))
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
    let title = "Hourly usage heatmap";
    if data.days.is_empty() {
        return empty(title, &no_data(partial, "hourly "), compact);
    }
    let max = data
        .days
        .values()
        .flat_map(|d| d.hours.values())
        .map(|h| h.usd)
        .fold(0., f64::max);
    let peak = data
        .days
        .values()
        .flat_map(|d| d.hours.values())
        .map(|h| h.total())
        .max()
        .unwrap_or(0);
    let level = |n: f64, cap: f64| {
        if n > 0. && cap > 0. {
            ((n / cap * 5. + 0.999) as u8).clamp(1, 5)
        } else {
            0
        }
    };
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
            let bucket = total.map_or(0, |t| level(t.usd, max));
            let token = total.map_or(0, |t| level(t.total() as f64, peak as f64));
            let gap = if total.is_some_and(|t| t.unpriced() > 0) {
                " price-gap"
            } else {
                ""
            };
            let mut info = total
                .map(|t| detail(t.usd, t.unpriced(), t.total()))
                .unwrap_or_else(|| {
                    if partial {
                        "No verified usage".into()
                    } else {
                        "No usage".into()
                    }
                });
            // A wall-clock cell may contain two occurrences. Keep the
            // aggregate and label both constituent readings with offsets.
            let repeats = d.hourly_roles.range((h, i32::MIN)..=(h, i32::MAX));
            if repeats.clone().take(2).count() > 1 {
                for ((_, offset), [a, b]) in repeats.rev() {
                    let zone = chrono::FixedOffset::east_opt(*offset).unwrap();
                    write!(
                        info,
                        " | UTC{zone}: {}",
                        detail(a.usd + b.usd, a.unpriced + b.unpriced, a.tokens + b.tokens)
                    )
                    .unwrap();
                }
            }
            let main = format!("{day} {h:02}:00");
            write!(html,r#"<span class="heatmap-cell heat-cell heat-{bucket} tok-{token}{gap}" role="gridcell" tabindex="0" aria-label="{main}: {}"><span class="heatmap-tooltip" aria-hidden="true"><span class="heatmap-tooltip-main">{main}</span><span class="heatmap-tooltip-detail">{info}</span></span></span>"#,info.replace(" | ",", ")).unwrap();
        }
    }
    html.push_str("</div>");
    html
}

pub fn heatmap(data: &Usage, partial: bool, compact: bool) -> String {
    let grid = grid(data, partial, compact);
    let basis = if data.all.total.unpriced() > 0 {
        r#"<p class="for-cost muted">Striped hours include unpriced tokens. Color shows only known API cost.</p>"#
    } else {
        ""
    };
    let details = tables::folded(tables::aggregate("Hourly", data, partial));
    format!(
        r#"<section class="section" data-report-section="hourly-heatmap"><h2>Hourly Heatmap</h2>{basis}<div class="chart-scroll heatmap-chart-scroll">{grid}</div>{details}</section>"#
    )
}
