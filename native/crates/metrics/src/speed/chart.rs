use super::{
    calendar::{Nav, hours},
    marks::{self, Endpoint, bucket_label, short},
    query::{Data, Stats},
};
use chrono::Days;
use chrono_tz::Tz;
use std::{collections::BTreeSet, fmt::Write};
use usage_view::{color, escape};

fn x(index: usize, n: usize) -> f64 {
    if n == 1 {
        50.
    } else {
        2. + index as f64 * 96. / (n - 1) as f64
    }
}

fn indices(n: usize, hours: &[String], budget: usize) -> Vec<usize> {
    if n <= 1 {
        return (0..n).collect();
    }
    let last = n - 1;
    let capacity = (budget / 72).clamp(2, 7).min(n);
    let mut chosen = BTreeSet::new();
    for i in 1..capacity - 1 {
        let target = i as f64 * last as f64 / (capacity - 1) as f64;
        let nearest = if hours.len() > 30 {
            (0..n)
                .filter(|&j| j == 0 || j == last || hours[j].contains("T00:00:"))
                .min_by(|a, b| {
                    (*a as f64 - target)
                        .abs()
                        .total_cmp(&(*b as f64 - target).abs())
                })
                .unwrap()
        } else {
            // Integer nearest with the earlier tick winning ties.
            (2 * i * last + capacity - 2) / (2 * (capacity - 1))
        };
        chosen.insert(nearest);
    }
    let mut result = vec![0];
    for j in chosen {
        if (j - result.last().unwrap()).min(last - j) * budget >= 72 * last {
            result.push(j);
        }
    }
    result.push(last);
    result
}

fn ticks(nav: &Nav, n: usize, hours: &[String]) -> String {
    let mut html = String::from(r#"<div class="speed-x-axis">"#);
    for (name, budget) in [("wide", 550), ("medium", 350), ("compact", 150)] {
        write!(html, r#"<div class="speed-ticks speed-ticks-{name}">"#).unwrap();
        for i in indices(n, hours, budget) {
            let (bucket, clock) = if hours.is_empty() {
                (
                    (nav.min_date + Days::new(i as u64)).to_string(),
                    String::new(),
                )
            } else {
                (
                    hours[i].clone(),
                    format!("<span>{}</span>", &hours[i][11..16]),
                )
            };
            let edge = if n == 1 {
                "middle"
            } else if i == 0 {
                "first"
            } else if i == n - 1 {
                "last"
            } else {
                "middle"
            };
            write!(html,r#"<time class="speed-tick speed-tick-{edge}" datetime="{bucket}" title="{}" style="left:{:.4}%"><span>{}</span>{clock}</time>"#,
                bucket_label(&bucket),x(i,n),&bucket[5..10]).unwrap();
        }
        html.push_str("</div>");
    }
    html + "</div>"
}

fn band(nav: &Nav) -> String {
    let n = nav.days();
    let half = 48. / (n - 1) as f64;
    let left = (x(nav.day_index(nav.window_start), n) - half).max(0.);
    let right = (x(nav.day_index(nav.window_end), n) + half).min(100.);
    format!(
        r#"<rect class="speed-selection" x="{left:.4}%" y="0" width="{:.4}%" height="100%"/>"#,
        right - left
    )
}

struct Point<'a> {
    index: usize,
    bucket: String,
    stats: &'a Stats,
}

fn scale(maximum: f64) -> (f64, Vec<f64>) {
    let raw = (maximum * 1.08 / 4.).max(0.01);
    let magnitude = 10_f64.powi(raw.log10().floor() as i32);
    let step = [1., 2., 2.5, 5., 10.]
        .into_iter()
        .map(|v| v * magnitude)
        .find(|v| *v >= raw)
        .unwrap_or(10. * magnitude);
    let count = (maximum * 1.08 / step).ceil() as usize;
    (
        count as f64 * step,
        (0..=count).map(|i| step * i as f64).collect(),
    )
}

pub(super) fn plot(data: &Data, nav: &Nav, tz: Tz, overview: bool) -> (String, String) {
    let hourly = !overview && nav.granularity == "hourly";
    let calendar = if hourly {
        hours(nav.window_start, nav.window_end, tz)
    } else {
        vec![]
    };
    let hour_labels: Vec<_> = calendar.iter().map(|h| h.label()).collect();
    let n = if hourly { calendar.len() } else { nav.days() };
    let mut series = vec![];
    let mut maximum: Option<f64> = None;
    for (model, s) in &data.models {
        let points: Vec<_> = if hourly {
            calendar
                .iter()
                .enumerate()
                .filter_map(|(index, k)| {
                    Some(Point {
                        index,
                        bucket: hour_labels[index].clone(),
                        stats: s.hourly.get(k)?,
                    })
                })
                .collect()
        } else {
            s.daily
                .range(nav.min_date..=nav.max_date)
                .map(|(&day, stats)| Point {
                    index: nav.day_index(day),
                    bucket: day.to_string(),
                    stats,
                })
                .collect()
        };
        for p in &points {
            maximum = Some(maximum.unwrap_or(0.).max(p.stats.p75));
        }
        if !points.is_empty() {
            series.push((model.as_str(), points));
        }
    }
    if !overview && series.is_empty() {
        return (
            r#"<div class="speed-empty">No measurable speed in this window.</div>"#.into(),
            String::new(),
        );
    }
    let (ceiling, levels) = scale(maximum.unwrap_or(1.));
    let (height, top, span, label) = if overview {
        (54, 6., 42., "Daily overview of the selected range")
    } else {
        (224, 10., 200., "Median observed output tokens per second")
    };
    let y = |value: f64| top + span * (1. - value / ceiling);
    let mut svg =
        format!(r#"<svg width="100%" height="{height}" role="group" aria-label="{label}">"#);
    let mut axis = String::new();
    if overview {
        svg.push_str(&band(nav));
    } else {
        for &v in &levels {
            write!(
                svg,
                r#"<line x1="0" y1="{0:.2}" x2="100%" y2="{0:.2}" class="speed-grid"/>"#,
                y(v)
            )
            .unwrap();
        }
        for &v in levels.iter().rev() {
            let text = format!("{v:.6}");
            write!(
                axis,
                r#"<span style="top:{:.2}px">{}</span>"#,
                y(v),
                text.trim_end_matches('0').trim_end_matches('.')
            )
            .unwrap();
        }
    }
    let mut rows = String::new();
    let mut tooltips = String::new();
    let mut endpoints = vec![];
    let mut i = 0;
    for (model, points) in series {
        let color = color(model);
        let mut previous = None;
        for p in &points {
            let s = p.stats;
            let px = x(p.index, n);
            let py = y(s.median);
            if let Some((last, lx, ly)) = previous
                && last + 1 == p.index
            {
                write!(svg,r#"<line class="speed-trend" x1="{lx:.4}%" y1="{ly:.2}" x2="{px:.4}%" y2="{py:.2}" stroke="{color}" stroke-width="2"/>"#).unwrap();
            }
            previous = Some((p.index, px, py));
            let description = format!(
                "{}\n{}\n{}",
                short(model),
                bucket_label(&p.bucket),
                marks::detail(s)
            );
            let aria = escape(&description).replace('\n', "&#10;");
            let key = format!("{}-{i}", if overview { "overview" } else { "point" });
            marks::tooltip(&mut tooltips, &key, &description, px);
            let marker = marks::marker(model, px, py, overview);
            if overview {
                let small = if s.small() {
                    r#" class="speed-point-small""#
                } else {
                    ""
                };
                write!(svg,r#"<g{small} data-speed-tip="{key}" style="color:{color}" role="img" aria-label="{aria}">{marker}</g>"#).unwrap();
            } else {
                let small = if s.small() { " speed-point-small" } else { "" };
                write!(svg,r##"<a class="speed-point{small}" href="#speed-detail-{i}" tabindex="0" data-speed-tip="{key}" aria-label="{aria}" style="color:{color}"><line class="speed-interval" x1="{px:.4}%" x2="{px:.4}%" y1="{:.2}" y2="{:.2}" />{marker}</a>"##,y(s.p25),y(s.p75)).unwrap();
                write!(rows,r#"<tr id="speed-detail-{i}" tabindex="0"><th scope="row">{}</th><td>{}</td><td>{:.1}</td><td>{:.1}-{:.1}</td><td>{}</td><td>{}</td><td>{}</td></tr>"#,
                    escape(model),p.bucket,s.median,s.p25,s.p75,s.n,s.tasks,s.sources).unwrap();
            }
            i += 1;
        }
        if !overview && let Some(p) = points.last() {
            endpoints.push(Endpoint {
                model,
                median: p.stats.median,
                y: y(p.stats.median),
                bucket: p.bucket.clone(),
            });
        }
    }
    svg.push_str("</svg>");
    if overview {
        return (
            format!(r#"<div class="speed-hover-scope">{svg}{tooltips}</div>"#),
            rows,
        );
    }
    let tick_html = ticks(nav, n, &hour_labels);
    let labels = marks::labels(&endpoints, &mut tooltips);
    (
        format!(
            r#"<div class="speed-chart"><div class="speed-unit">tok/s</div><div class="speed-chart-grid speed-hover-scope"><div class="speed-y-axis" aria-hidden="true">{axis}</div><div class="speed-plot">{svg}{tick_html}</div>{labels}{tooltips}</div></div>"#
        ),
        rows,
    )
}
