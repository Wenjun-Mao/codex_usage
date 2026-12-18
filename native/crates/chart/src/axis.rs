use crate::calendar::{Bucket, Span, local, seconds};
use chrono::{Offset, Timelike};
use chrono_tz::Tz;
use std::{collections::BTreeSet, fmt::Write};
use usage_view::{compact, escape};

pub fn timestamp(at: i64, tz: Tz) -> String {
    local(at, tz).format("%Y-%m-%d %H:%M:%S %z").to_string()
}

pub fn timeline(domain: Span, buckets: &[Bucket], daily: bool, tz: Tz) -> String {
    let Span { start, end } = domain;
    let first = local(start, tz);
    let single = first.date_naive() == local(end - 1, tz).date_naive();
    let mut candidates = vec![start];
    let mut offsets = BTreeSet::new();
    for b in buckets {
        let at = b.bounds.start;
        let d = local(at, tz);
        offsets.insert(d.offset().fix().to_string());
        if at != start && (daily || end - start <= 86_400_000_000 || d.hour() == 0) {
            candidates.push(at);
        }
    }
    offsets.insert(local(end, tz).offset().fix().to_string());
    candidates.push(end);
    let mut ticks = vec![start, end];
    for n in [2, 1, 3] {
        let target = start + (end - start) * n / 4;
        let candidate = *candidates
            .iter()
            .min_by_key(|&&at| at.abs_diff(target))
            .unwrap();
        if ticks
            .iter()
            .all(|at| at.abs_diff(candidate) * 100 >= (end - start) as u64 * 18)
        {
            ticks.push(candidate);
        }
    }
    ticks.sort_unstable();
    let center = ticks[1..ticks.len() - 1]
        .iter()
        .min_by_key(|&&at| at.abs_diff(start + (end - start) / 2))
        .copied();
    let rows = if daily || single { 1 } else { 2 };
    let mut out = format!(
        r#"<div class="ub-time-axis" style="--ub-tick-rows:{rows}" data-start="{:.6}" data-end="{:.6}" aria-label="Time axis">"#,
        seconds(start),
        seconds(end)
    );
    for at in ticks {
        let d = local(at, tz);
        let mut clock = if single && d.date_naive() > first.date_naive() && d.hour() == 0 {
            "24:00".into()
        } else {
            d.format("%H:%M").to_string()
        };
        if offsets.len() > 1 {
            write!(clock, " {}", d.format("%Z")).unwrap();
        }
        let date = d.format("%b %d");
        let label = if daily {
            date.to_string()
        } else if single {
            clock
        } else {
            format!("{date}<br>{clock}")
        };
        let class = if at == start {
            "first"
        } else if at == end {
            "last"
        } else if Some(at) == center {
            "middle ub-tick-center"
        } else {
            "middle ub-tick-secondary"
        };
        // Interior ticks lie in [18,82]%, so four decimal places give
        // the reference's six significant digits. Endpoints are exact.
        let percent = format!("{:.4}", domain.fraction(at) * 100.);
        let percent = percent.trim_end_matches('0').trim_end_matches('.');
        write!(out,r#"<span class="ub-tick {class}" style="left:{percent}%" data-at="{:.6}" title="{}"><span>{label}</span></span>"#,seconds(at),timestamp(at,tz)).unwrap();
    }
    let zone = offsets
        .into_iter()
        .map(|s| format!("UTC{s}"))
        .collect::<Vec<_>>()
        .join(" / ");
    let prefix = if single && !daily {
        format!("{} · ", first.format("%b %d, %Y"))
    } else {
        String::new()
    };
    format!(r#"{out}</div><div class="ub-time-context">{prefix}{tz} · {zone}</div>"#)
}

pub fn ceiling(max: f64) -> f64 {
    if max <= 0. {
        return 1.;
    }
    let exponent = max.log10().floor() as i32;
    // Compute each grid value from its decimal expression to avoid
    // incrementing a tick when the maximum is already on it.
    (2..=20)
        .map(|n| {
            format!("{}e{}", 5 * n, exponent - 1)
                .parse::<f64>()
                .unwrap()
        })
        .find(|&v| v >= max)
        .unwrap_or(max)
}

pub fn numeric(values: [f64; 3], unit: &str, exact: [String; 3]) -> String {
    let labels = |scale| values.map(|v| compact(v / scale, unit, true));
    let mut ticks = labels(1.);
    let mut out = String::new();
    if ticks.iter().any(|s| s.len() > 12)
        || (values[0] != values[2] && (ticks[0] == ticks[1] || ticks[1] == ticks[2]))
    {
        let power = values[0].log10().floor() as i32;
        let scale = 10f64.powi(power);
        ticks = labels(scale);
        let multiplier = if (-6..=12).contains(&power) {
            scale.to_string()
        } else {
            format!("10<sup>{power}</sup>")
        };
        write!(
            out,
            r#"<small class="ub-scale">× {multiplier} {unit}</small>"#
        )
        .unwrap();
    }
    for (title, label) in exact.iter().zip(ticks) {
        write!(
            out,
            r#"<span title="{title} {unit}">{}</span>"#,
            escape(&label)
        )
        .unwrap();
    }
    out
}

pub fn left(max: f64, unit: &str) -> String {
    if max <= 0. {
        return "<span>No known values</span><span></span><span>0 known</span>".into();
    }
    let top = ceiling(max);
    let values = [top, top / 2., 0.];
    // The top and middle are floating-point tick values while the
    // baseline is an integer. Titles preserve that displayed precision.
    numeric(
        values,
        unit,
        values.map(|v| {
            if v != 0. && v.fract() == 0. && v < 1e16 {
                format!("{v:.1}")
            } else {
                v.to_string()
            }
        }),
    )
}
