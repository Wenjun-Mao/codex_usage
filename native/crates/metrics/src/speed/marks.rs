use super::query::Stats;
use chrono::Datelike;
use std::fmt::Write;
use usage_view::{color, escape, number, slot};

const MARKERS: [&str; 12] = [
    r#"<rect x="-4" y="-4" width="8" height="8"/>"#,
    r#"<circle cx="0" cy="0" r="4"/>"#,
    r#"<path d="M0 -5 5 0 0 5 -5 0Z"/>"#,
    r#"<path d="M-5 -3 5 -3 0 5Z"/>"#,
    r#"<path d="M0 -5 4 -2 3 4 -3 4 -4 -2Z"/>"#,
    r#"<path d="M0 -5 5 4 -5 4Z"/>"#,
    r#"<circle cx="0" cy="0" r="4"/>"#,
    r#"<circle cx="0" cy="0" r="4"/>"#,
    r#"<path d="M-5 0 -2.5 -4.3 2.5 -4.3 5 0 2.5 4.3 -2.5 4.3Z"/>"#,
    r#"<path d="M0 -5 1.5 -1.5 5 0 1.5 1.5 0 5 -1.5 1.5 -5 0 -1.5 -1.5Z"/>"#,
    r#"<path d="M-2 -5 2 -5 2 -2 5 -2 5 2 2 2 2 5 -2 5 -2 2 -5 2 -5 -2 -2 -2Z"/>"#,
    r#"<path d="M-5 -3 -3 -5 0 -2 3 -5 5 -3 2 0 5 3 3 5 0 2 -3 5 -5 3 -2 0Z"/>"#,
];

pub(super) fn legend(model: &str) -> String {
    format!(
        r#"<span><svg viewBox="-6 -6 12 12" width="12" height="12" aria-hidden="true" style="color:{}">{}</svg>{}</span>"#,
        color(model),
        MARKERS[slot(model) as usize],
        escape(model)
    )
}

pub(super) fn marker(model: &str, x: f64, y: f64, overview: bool) -> String {
    let slot = slot(model);
    let shape = MARKERS[slot as usize];
    let inner = if overview {
        format!(r#"<g transform="scale(.65)">{shape}</g>"#)
    } else {
        shape.into()
    };
    format!(
        r#"<g class="speed-marker" data-model-slot="{slot}" style="transform:translate({x:.4}%,{y:.2}px);transform-box:view-box">{inner}</g>"#
    )
}

pub(super) fn short(model: &str) -> String {
    if let Some((v, tier)) = model.strip_prefix("gpt-").and_then(|s| s.split_once('-'))
        && matches!(tier, "astra" | "sol" | "terra" | "luna")
        && v.split('.')
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    {
        return format!("{}{} {v}", tier[..1].to_uppercase(), &tier[1..]);
    }
    model.into()
}

pub(super) fn detail(s: &Stats) -> String {
    let plural = if s.tasks == 1 { "" } else { "s" };
    let small = if s.small() {
        "\nSmall sample (fewer than 20 responses)"
    } else {
        ""
    };
    format!(
        "Median speed: {:.1} tokens/s\nTypical range (middle 50%): {:.1}-{:.1} tokens/s\n{} responses across {} task{plural}{small}",
        s.median,
        s.p25,
        s.p75,
        number(s.n),
        number(s.tasks)
    )
}

// All bucket strings originate from validated local dates or Hour::label.
pub(super) fn bucket_label(bucket: &str) -> String {
    let d = chrono::NaiveDate::parse_from_str(&bucket[..10], "%Y-%m-%d").unwrap();
    let mut label = format!("{} {}, {}", d.format("%b"), d.day(), d.year());
    if bucket.len() > 10 {
        write!(label, " at {} (UTC{})", &bucket[11..16], &bucket[19..]).unwrap();
    }
    label
}

pub(super) fn tooltip(out: &mut String, key: &str, description: &str, x: f64) {
    let mut lines = description.lines();
    write!(out,r#"<span class="speed-tooltip" data-speed-tip-for="{key}" role="tooltip" aria-hidden="true" style="--speed-tip-x:{x:.4}%"><strong>{}</strong>"#,escape(lines.next().unwrap_or_default())).unwrap();
    for line in lines {
        write!(out, "<span>{}</span>", escape(line)).unwrap();
    }
    write!(out,r#"</span><style>.speed-hover-scope:has([data-speed-tip="{key}"]:hover)>.speed-tooltip[data-speed-tip-for="{key}"],.speed-hover-scope:not(:has([data-speed-tip]:hover)):has([data-speed-tip="{key}"]:focus-visible)>.speed-tooltip[data-speed-tip-for="{key}"]{{opacity:1;visibility:visible}}</style>"#).unwrap();
}

pub(super) struct Endpoint<'a> {
    pub model: &'a str,
    pub median: f64,
    pub y: f64,
    pub bucket: String,
}

pub(super) fn labels(endpoints: &[Endpoint], tooltips: &mut String) -> String {
    if endpoints.is_empty() {
        return String::new();
    }
    let mut order = Vec::new();
    for (i, p) in endpoints.iter().enumerate() {
        let desc = format!(
            "{}\n{}\nMedian speed: {:.1} tokens/s",
            short(p.model),
            bucket_label(&p.bucket),
            p.median
        );
        tooltip(tooltips, &format!("series-{i}"), &desc, 100.);
        order.push((i, p));
    }
    order.sort_by(|(_, a), (_, b)| a.y.total_cmp(&b.y).then(a.model.cmp(b.model)));
    let mut positions = Vec::new();
    let mut floor = 10.;
    for (_, p) in &order {
        let y = (p.y - 14.).max(floor);
        positions.push(y);
        floor = y + 28.;
    }
    let mut ceiling = 182.;
    for y in positions.iter_mut().rev() {
        *y = y.min(ceiling);
        ceiling = *y - 28.;
    }
    let list = if order.len() > 7
        || endpoints
            .iter()
            .any(|p| short(p.model).chars().count() > 11)
    {
        " speed-series-list"
    } else {
        ""
    };
    let mut html = format!(
        r#"<div class="speed-series-labels{list}" aria-label="Latest measured speed by model">"#
    );
    for ((i, p), y) in order.into_iter().zip(positions) {
        write!(html,r#"<span class="speed-series-label" style="top:{y:.2}px;color:{}" data-speed-tip="series-{i}"><strong>{}</strong><small>{:.1} tok/s</small></span>"#,
            color(p.model),escape(&short(p.model)),p.median).unwrap();
    }
    html + "</div>"
}
