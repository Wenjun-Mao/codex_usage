use crate::{
    axis,
    calendar::{Bucket, Span},
    composition::{Bar, Composition, Key, Legend, display},
    navigation::{Navigation, State},
    overlay::Layer,
};
use chrono_tz::Tz;
use std::{collections::BTreeMap, fmt::Write};
use usage_view::escape;

pub fn target(state: &State, b: &Bucket) -> State {
    let mut t = state.clone();
    if state.daily() {
        t.grain = "hourly".into();
        t.day = b.day;
        t.detail = format!("day:{}", b.key);
    } else {
        t.detail = format!("hour:{}", b.key);
    }
    t
}

struct Plot<'a> {
    compact: bool,
    unit: &'a str,
    domain: Span,
    maximum: f64,
    legend: &'a BTreeMap<Key<'a>, Legend<'a>>,
    marks: String,
    hits: String,
}

fn horizontal(domain: Span, bounds: Span, compact: bool) -> (f64, f64) {
    // Subtract durations before normalizing. Subtracting two scaled
    // positions can push a one-pixel bar below the resolution threshold.
    let half_slot =
        (bounds.end - bounds.start) as f64 / (domain.end - domain.start).max(1) as f64 * 360.;
    // Keep short ranges at most as wide as a bar in a typical seven-day
    // view. Marks, tooltip targets and incomplete flags share the midpoint.
    let start = domain.fraction(bounds.start) * 720.;
    if compact && half_slot > 720. / 14. {
        let width = 720. / 14.;
        (start + half_slot - width / 2., width)
    } else {
        (start + half_slot / 2., half_slot)
    }
}

#[test]
fn sparse_bars_keep_their_time_centers_without_stretching() {
    for count in [1, 2, 3, 7, 24] {
        let domain = Span {
            start: 0,
            end: count,
        };
        for start in 0..count {
            let (x, w) = horizontal(
                domain,
                Span {
                    start,
                    end: start + 1,
                },
                true,
            );
            let expected = (start as f64 + 0.5) * 720. / count as f64;
            assert!((x + w / 2. - expected).abs() < 1e-9);
            assert!((w - 360. / count.max(7) as f64).abs() < 1e-9);
            let bounds = Span {
                start,
                end: start + 1,
            };
            let (left, width) = horizontal(domain, bounds, false);
            assert!((left + width / 2. - expected).abs() < 1e-9);
            assert!((width - 360. / count as f64).abs() < 1e-9);
        }
    }
}

#[test]
fn one_pixel_width_stays_on_the_bar_side_of_the_threshold() {
    let day = 86_400_000_000;
    let bucket = Span {
        start: 12 * day,
        end: 13 * day,
    };
    let measure = |days| {
        horizontal(
            Span {
                start: 0,
                end: days * day,
            },
            bucket,
            true,
        )
    };
    assert_eq!(measure(360), (24.5, 1.0));
    assert!(measure(359).1 > 1.);
    assert!(measure(361).1 < 1.);
}

impl Plot<'_> {
    fn bucket(&mut self, b: &Bucket, bar: &Bar, context: &str, href: &str) {
        let unit = self.unit;
        let (x, width) = horizontal(self.domain, b.bounds, self.compact);
        let center = x + width / 2.;
        let mut bottom = 180.;
        let Bar {
            segments,
            total,
            coverage,
            details,
        } = bar;
        let (total, incomplete) = (*total, coverage.incomplete());
        let details = if details.is_empty() {
            "No captured local usage; not measured zero workload".into()
        } else {
            escape(details)
        };
        let mut descriptions = vec![];
        let mut rows = String::new();
        let mut drawn = false;
        for &(key, v, rates) in segments {
            let Legend { name, color } = &self.legend[&key];
            let text = rates.label(display(v, unit));
            let description = format!("{name}: {text}");
            write!(rows,r#"<span class="ub-hover-row"><i style="background:{color}"></i><span>{}</span><strong>{}</strong></span>"#,escape(name),escape(&text)).unwrap();
            if v > 0. {
                let exact = escape(&description);
                let size = v / self.maximum * 180.;
                if size < 1. || width < 1. {
                    write!(self.marks,r#"<line class="ub-tiny-segment" x1="{x:.3}" x2="{:.3}" y1="{bottom:.3}" y2="{bottom:.3}" stroke="{color}" stroke-width=".75" vector-effect="non-scaling-stroke"><desc>{context} | {exact} | {details} (below chart resolution)</desc></line>"#,x+width).unwrap();
                } else {
                    write!(self.marks,r#"<rect x="{x:.3}" y="{:.3}" width="{width:.3}" height="{size:.6}" fill="{color}"><desc>{context} | {exact} | {details}</desc></rect>"#,bottom-size).unwrap();
                }
                bottom -= size;
                drawn = true;
            }
            descriptions.push(description);
        }
        let total_name = if incomplete { "Known total" } else { "Total" };
        let summary = if coverage.unavailable() {
            coverage.label(String::new())
        } else {
            format!("{total_name} {}", display(total, unit))
        };
        let mut label = format!(
            "Inspect {context} | {summary} | {}",
            descriptions.join("; ")
        );
        if incomplete {
            let note = if unit == "credits" {
                "Unknown estimated credits; not known zero"
            } else {
                "Unknown or API-excluded values; not zero"
            };
            let desc = if unit == "credits" {
                note
            } else {
                "Unknown or API-excluded cost; not zero"
            };
            write!(self.marks,r#"<path d="M{center:.3},175 l4,5 l-4,5 l-4,-5 z" fill="none" stroke="var(--text)" vector-effect="non-scaling-stroke"><desc>{context} | {details} | {desc}</desc></path>"#).unwrap();
            write!(label, " | {note}").unwrap();
            write!(rows, r#"<span class="ub-hover-note">{note}</span>"#).unwrap();
        } else if !drawn {
            if segments.is_empty() {
                rows += r#"<span class="ub-hover-note">No captured local usage; not proof of zero account workload</span>"#;
            }
            let value = escape(&display(total, unit));
            write!(self.marks,r#"<rect x="{x:.3}" y="0" width="{width:.3}" height="180" fill="transparent"><desc>Inspect {context} | total {value} | {details} | no captured local usage; not proof of zero account workload</desc></rect>"#).unwrap();
        }
        let hit = if segments.is_empty() {
            180.
        } else {
            (total / self.maximum * 180.).max(6.)
        };
        let left = x / 7.2;
        let w = width / 7.2;
        write!(self.hits,r#"<span class="ub-hover-bucket" style="--ub-tip-x:{:.6}%"><a class="ub-hover-target" tabindex="0" href="{href}" aria-label="{}" style="left:clamp(0px,{left:.6}%,max(0px,calc(100% - max(3px,{w:.6}%))));width:max(3px,{w:.6}%);top:{:.6}px;height:{hit:.6}px"><span class="ub-hover-hit" title="" aria-hidden="true"></span></a><span class="ub-hover-tooltip" role="tooltip" aria-hidden="true"><strong class="ub-hover-time">{}</strong><span class="ub-hover-total">{}</span>{rows}</span></span>"#,center/7.2,escape(&label),187.-hit,escape(context),escape(&summary)).unwrap();
    }
}

pub fn render(
    nav: &mut Navigation,
    buckets: &[Bucket],
    domain: Span,
    tz: Tz,
    composition: &Composition,
    layer: Layer,
    compact: bool,
) -> String {
    let state = nav.state;
    let unit = state.metric.as_str();
    let max = composition
        .bars
        .iter()
        .map(|bar| bar.total)
        .fold(0., f64::max);
    let mut plot = Plot {
        compact,
        unit,
        domain,
        maximum: axis::ceiling(max),
        legend: &composition.legend,
        marks: String::new(),
        hits: String::new(),
    };
    for (b, bar) in buckets.iter().zip(&composition.bars) {
        let context = if state.daily() {
            b.key.clone()
        } else {
            axis::timestamp(b.bounds.start, tz)
        };
        plot.bucket(b, bar, &context, &nav.href(target(state, b)));
    }
    let title = match unit {
        "tokens" => "Tokens",
        "credits" => "Estimated Standard credits",
        _ => "API-equivalent cost ($)",
    };
    let subtitle = if state.daily() {
        "Daily selected range"
    } else {
        "Chronological local hours"
    };
    let mut legend = String::from(r#"<div class="ub-legend">"#);
    let mut swatches = String::new();
    let entries = composition
        .legend
        .iter()
        .filter(|(k, _)| k.is_some())
        .map(|(_, e)| e)
        .chain(composition.legend.get(&None));
    for (i, item) in entries.enumerate() {
        let icon = format!(r#"<i style="background:{}"></i>"#, item.color);
        if i < 3 {
            swatches += &icon;
        }
        write!(legend, "<span>{icon}{}</span>", escape(item.name)).unwrap();
    }
    legend += "</div>";
    let mut out = format!(
        r#"<div class="ub-axis-linked" data-layout="axis-linked"><div class="ub-linked-head"><div class="ub-linked-heading ub-usage-heading"><div class="ub-linked-axis-name"><span class="ub-bar-key" aria-hidden="true">{swatches}</span><strong>{title}</strong></div><div class="ub-note">{subtitle} &middot; selected projects</div>{legend}</div>"#
    );
    let shared = !layer.axis.is_empty();
    let mut label = title.to_owned();
    if shared {
        let name = if state.overlay == "weekly" {
            "Allowance Remaining"
        } else {
            "Credit Balance"
        };
        write!(out,r#"<div class="ub-linked-heading ub-account-heading"><div class="ub-linked-axis-name ub-account-title" title="{}"><i class="ub-dot-key" aria-hidden="true"></i><strong>{name}</strong></div>{}</div>"#,escape(&layer.name),layer.key).unwrap();
        write!(label, "; {}", layer.name).unwrap();
    }
    let (class, room) = if shared { (" ub-shared", 4) } else { ("", 0) };
    let width = 720 + room * 2;
    write!(out,r#"</div><div class="ub-chart{class}" style="--ub-axis-height:180px"><div class="ub-axis">{}</div><div class="ub-scroll">{}<svg width="100%" height="188" viewBox="{} -4 {width} 188" preserveAspectRatio="none" style="width:{:.6}%;margin-left:{:.6}%" role="img" aria-label="{}">"#,axis::left(max,unit),plot.hits,-room,width as f64/7.2,-room as f64/7.2,escape(&label)).unwrap();
    for y in [0, 90, 180] {
        write!(
            out,
            r#"<line x1="0" x2="720" y1="{y}" y2="{y}" stroke="var(--border)"/>"#
        )
        .unwrap();
    }
    out += &plot.marks;
    out += &layer.marks;
    out += "</svg>";
    out += &axis::timeline(domain, buckets, state.daily(), tz);
    out += "</div>";
    if shared {
        write!(
            out,
            r#"<div class="ub-axis ub-right-axis">{}</div>"#,
            layer.axis
        )
        .unwrap();
    }
    out += "</div>";
    if state.overlay == "balance" && shared {
        write!(out, r#"<p class="ub-note">{}</p>"#, escape(&layer.name)).unwrap();
    }
    out + &layer.warning + "</div>"
}
