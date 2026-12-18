use crate::{
    axis,
    calendar::{Span, micros, stamp},
    reduction::{Reduction, Sample},
};
use anyhow::{Result, ensure};
use chrono_tz::Tz;
use serde_json::Value;
use std::fmt::Write;
use usage_view::{compact, escape};

// Account accepts at most 18 whole (or exactly 10^18) and 18
// fractional digits. An extra decimal place fits the axis midpoint.
const BASE: i128 = 1_000_000_000_000_000_000;

fn parse(s: &str) -> Result<i128> {
    let (a, b) = s.split_once('.').unwrap_or((s, ""));
    ensure!(
        a.len() <= 19 && b.len() <= 18 && a.bytes().chain(b.bytes()).all(|b| b.is_ascii_digit()),
        "invalid balance decimal"
    );
    let value = a.parse::<i128>()? * BASE
        + if b.is_empty() {
            0
        } else {
            b.parse::<i128>()? * 10i128.pow(18 - b.len() as u32)
        };
    ensure!(value <= BASE * BASE, "balance outside account bounds");
    Ok(value)
}

fn exact(tenths: i128, places: usize) -> String {
    let base = BASE * 10;
    let fraction = format!("{:019}", tenths % base);
    let len = places.max(fraction.trim_end_matches('0').len());
    if len == 0 {
        return (tenths / base).to_string();
    }
    format!("{}.{}", tenths / base, &fraction[..len])
}

pub fn as_float(value: i128) -> f64 {
    value as f64 / BASE as f64
}

fn unlimited(v: &Value) -> bool {
    v["unlimited"] == 1 || v["unlimited"] == true
}
fn finite(v: &Value) -> bool {
    v["balance"].is_string()
        && !unlimited(v)
        && v["diagnostic"].as_str().unwrap_or_default().is_empty()
}

pub fn reduce<'a>(
    points: &'a [(f64, Value)],
    span: Span,
    tz: Tz,
) -> Result<Vec<Sample<&'a Value>>> {
    let mut reducer = Reduction::new(tz, span);
    let mut accept = |(t, v): &'a (f64, Value)| -> Result<()> {
        let value = if finite(v) {
            Some(parse(v["balance"].as_str().unwrap())?)
        } else {
            None
        };
        let sample = Sample {
            order: 0,
            at: micros(*t),
            point: v,
            value,
            boundary: false,
            conflict: false,
        };
        reducer.push(sample, |a, b| {
            !finite(a)
                || !finite(b)
                || a["plan"] != b["plan"]
                || b["change"].is_null()
                || (a["timestamp"] == b["timestamp"] && a["balance"] != b["balance"])
        })
    };
    if points.is_sorted_by(|a, b| a.0 <= b.0) {
        let a = points.partition_point(|(t, _)| micros(*t) < span.start);
        let b = points.partition_point(|(t, _)| micros(*t) < span.end);
        for p in &points[a.saturating_sub(1)..(b + 1).min(points.len())] {
            accept(p)?;
        }
    } else {
        // Sort only the displayed subset. Preserve the original read-order
        // adjacency/deltas on the values; never recompute them in time order.
        let mut prior = None;
        let mut next = None;
        let mut visible = vec![];
        for p in points {
            match micros(p.0) {
                t if t < span.start => {
                    if prior.is_none_or(|a: &(f64, Value)| a.0 <= p.0) {
                        prior = Some(p)
                    }
                }
                t if t >= span.end => {
                    if next.is_none_or(|a: &(f64, Value)| a.0 > p.0) {
                        next = Some(p)
                    }
                }
                _ => visible.push(p),
            }
        }
        visible.sort_by(|a, b| a.0.total_cmp(&b.0));
        for p in prior.into_iter().chain(visible).chain(next) {
            accept(p)?;
        }
    }
    reducer.finish()
}

pub fn scale(low: &Sample<&Value>, high: &Sample<&Value>) -> (String, String) {
    let (min, max) = (low.value.unwrap(), high.value.unwrap());
    let places = |sample: &Sample<&Value>| {
        sample.point["balance"]
            .as_str()
            .unwrap()
            .split_once('.')
            .map_or(0, |(_, digits)| digits.len())
    };
    let (lo, hi) = (places(low), places(high));
    let actual = [max * 10, (max + min) * 5, min * 10];
    // Decimal division by two keeps the more precise endpoint scale,
    // adding a digit only if the midpoint cannot otherwise be represented.
    let titles = [
        exact(actual[0], hi),
        exact(actual[1], hi.max(lo)),
        exact(actual[2], lo),
    ];
    let mut values = actual.map(|v| as_float(v) / 10.);
    let labels = values.map(|v| compact(v, "credits", true));
    let mut name =
        String::from("Credit balance · account-wide · right axis · observed range, not zero-based");
    if min != max && (labels[0] == labels[1] || labels[1] == labels[2]) {
        values = actual.map(|v| as_float(v - min * 10) / 10.);
        write!(name, " · Axis offset: +{} credits", titles[2]).unwrap();
    }
    (axis::numeric(values, "credits", titles), name)
}

pub fn table(points: &[(f64, Value)], span: Span) -> Result<String> {
    let mut rows = String::new();
    let mut count = 0;
    let (mut inside, mut valid) = (false, false);
    for (t, v) in points {
        let at = micros(*t);
        if at < span.start {
            continue;
        }
        let origin = v["origin"].as_str();
        let from = origin.map(stamp).transpose()?;
        if at >= span.end && from.is_none_or(|a| a >= span.end) {
            continue;
        }
        let when = v["timestamp"].as_str().unwrap_or_default();
        inside |= span.contains(at);
        valid |= span.contains(at) && finite(v);
        let balance = if finite(v) {
            v["balance"].as_str().unwrap()
        } else if unlimited(v) {
            "Unlimited"
        } else {
            "Unknown"
        };
        let plan = v["plan"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or("plan unavailable");
        let interval = origin.map_or_else(|| when.to_owned(), |a| format!("{a} to {when}"));
        let mut movement = match v["change"].as_str() {
            None => format!("Unknown: {}", v["reason"].as_str().unwrap_or_default()),
            Some(s) if s.starts_with('-') => format!("Net decrease {s} credits"),
            Some(s) if parse(s)? > 0 => {
                format!("Increase +{s} credits (purchase/grant/refund/adjustment possible)")
            }
            Some(s) => format!("Unchanged {s} credits"),
        };
        movement += if from.is_some_and(|a| a < span.start || at >= span.end) {
            "; boundary-crossing, unallocatable"
        } else {
            "; interval net change, not hourly allocation"
        };
        count += 1;
        write!(
            rows,
            "<tr><td>{} | balance {} credits | {}</td><td>{}</td><td>{}</td></tr>",
            escape(when),
            escape(balance),
            escape(plan),
            escape(&interval),
            escape(&movement)
        )
        .unwrap();
    }
    let availability = if valid {
        ""
    } else if inside {
        "No finite valid balances among in-domain captures."
    } else if count > 0 {
        "No in-domain balance captures; spanning evidence retained."
    } else {
        "Credit balance unavailable: no captures or spanning evidence."
    };
    Ok(format!(
        r#"<p class="ub-note">{availability}</p><details><summary>Exact balances and net-change intervals ({count})</summary><div class="table-wrap"><table><thead><tr><th>Captured balance / plan</th><th>Original UTC interval</th><th>Account-wide net change</th></tr></thead><tbody>{rows}</tbody></table></div></details>"#
    ))
}
