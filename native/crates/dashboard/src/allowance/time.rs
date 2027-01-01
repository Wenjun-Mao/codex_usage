use chrono::{DateTime, SecondsFormat, TimeZone, Utc};
use chrono_tz::Tz;
use serde_json::Value;
use usage_view::{decimal, escape};

pub fn label(v: &Value, fallback: &str) -> String {
    escape(v.as_str().filter(|s| !s.is_empty()).unwrap_or(fallback))
}

pub fn values(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

pub fn percent(v: f64) -> String {
    if v > 0. && v < 0.01 {
        "&lt;0.01".into()
    } else if v > 99.99 && v < 100. {
        "&gt;99.99".into()
    } else {
        escape(&decimal(v, 2, true))
    }
}

pub fn duration(v: &Value) -> String {
    match v.as_i64() {
        Some(n) if n % 1440 == 0 => format!("{} days", n / 1440),
        Some(n) if n % 60 == 0 => format!("{} hours", n / 60),
        Some(n) => format!("{n} min"),
        _ => "Unknown duration".into(),
    }
}
pub fn series(v: &Value) -> String {
    format!(
        "{} · {} · {}",
        label(&v["limit_id"], ""),
        label(&v["plan"], "Unknown plan"),
        duration(&v["duration_minutes"])
    )
}
pub fn at(v: &Value, tz: Tz) -> Option<DateTime<Tz>> {
    if let Some(s) = v.as_str() {
        return Some(DateTime::parse_from_rfc3339(s).ok()?.with_timezone(&tz));
    }
    let us = (v.as_f64()? * 1e6).round_ties_even();
    DateTime::<Utc>::from_timestamp_micros(us as i64).map(|dt| dt.with_timezone(&tz))
}

pub fn observation_dates(start: &Value, end: &Value, tz: Tz) -> String {
    let (Some(from), Some(to)) = (at(start, tz), at(end, tz)) else {
        return "Observation dates unavailable".into();
    };
    let (from, to) = (from.date_naive(), to.date_naive());
    if from == to {
        format!("Observed {from}")
    } else {
        format!("Observed {from}–{to}")
    }
}

pub fn observed(v: &Value, tz: Tz, full: bool) -> String {
    let Some(local) = at(v, tz) else {
        return "time unavailable".into();
    };
    display(&local, full)
}

fn display(local: &DateTime<Tz>, full: bool) -> String {
    let fmt = if full {
        "%Y-%m-%d %H:%M:%S"
    } else {
        "%Y-%m-%d %H:%M"
    };
    let mut s = local.format(fmt).to_string();
    if full && local.timestamp_subsec_micros() != 0 {
        s.push_str(&format!(".{:03}", local.timestamp_subsec_millis()));
    }
    format!("{s} {}", local.format("%Z"))
}
fn iso<T: TimeZone>(d: &DateTime<T>, full: bool) -> String {
    let precision = if full && d.timestamp_subsec_micros() != 0 {
        SecondsFormat::Micros
    } else {
        SecondsFormat::Secs
    };
    d.to_rfc3339_opts(precision, false)
}

pub fn utc(v: &Value) -> Option<String> {
    at(v, chrono_tz::UTC).map(|d| iso(&d, true))
}

pub fn reading(v: &Value, tz: Tz, full: bool) -> String {
    let Some(stamp) = v.as_str().filter(|s| !s.is_empty()) else {
        return if full {
            "Not captured"
        } else {
            "time unavailable"
        }
        .into();
    };
    let Ok(source) = DateTime::parse_from_rfc3339(stamp) else {
        return "time unavailable".into();
    };
    let title = if full {
        format!(" title=\"UTC: {}\"", iso(&source.to_utc(), true))
    } else {
        String::new()
    };
    format!(
        "<time datetime=\"{}\"{title}>{}</time>",
        iso(&source, full),
        display(&source.with_timezone(&tz), full)
    )
}
pub fn short(v: &Value, tz: Tz, approx: bool) -> String {
    let Some(d) = at(v, tz) else {
        return "Unavailable".into();
    };
    let iso = iso(&d, true);
    let mark = if approx { "~" } else { "" };
    format!(
        "{mark}<time datetime=\"{iso}\" title=\"{iso}\">{}</time>",
        d.format("%b %d, %H:%M")
    )
}
fn reset_display(d: &DateTime<Tz>) -> String {
    let offset = d.format("%:z").to_string().replace('-', "\u{2212}");
    format!("{} (UTC{offset})", d.format("%Y-%m-%d %H:%M %Z"))
}

pub fn reset_label(v: &Value, tz: Tz) -> String {
    at(v, tz)
        .map(|d| reset_display(&d))
        .unwrap_or_else(|| "Unavailable".into())
}

pub fn reset(v: &Value, tz: Tz) -> String {
    let Some(d) = at(v, tz) else {
        return "Unavailable".into();
    };
    format!(
        "<time datetime=\"{}\">{}</time>",
        d.format("%Y-%m-%dT%H:%M%:z"),
        reset_display(&d)
    )
}
