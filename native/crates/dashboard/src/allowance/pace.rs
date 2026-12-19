use super::time::{at, label, values};
use serde_json::{Value, json};
use std::fmt::Write;
use usage_query::Selection;

pub(super) fn span(seconds: f64, cycle: bool) -> String {
    let mut m = (seconds / 60.).round_ties_even().max(0.) as i64;
    let mut parts = Vec::new();
    if cycle && m >= 1440 {
        parts.push(format!("{}d", m / 1440));
        m %= 1440;
    }
    if m >= 60 {
        parts.push(format!("{}h", m / 60));
        m %= 60;
    }
    if m > 0 || parts.is_empty() {
        parts.push(format!("{m}m"));
    }
    parts.join(" ")
}

fn runout(s: &Selection, t: f64) -> String {
    let Some(local) = at(&json!((t / 900.).round_ties_even() * 900.), s.timezone) else {
        return "time unavailable".into();
    };
    let day = match (local.date_naive() - s.today).num_days() {
        0 => "today".to_string(),
        1 => "tomorrow".into(),
        _ => local.date_naive().to_string(),
    };
    let title = local.format("%Y-%m-%d %H:%M %Z (UTC%:z)");
    format!(
        "<time datetime=\"{}\" title=\"{title}\" aria-label=\"{title}\">{day}, {}</time>",
        local.to_rfc3339(),
        local.format("%H:%M %Z")
    )
}

pub(super) enum Forecast {
    Awaiting,
    Full,
    Insufficient,
    NearReset,
    Early { at: f64, gap: String },
    Remaining(String),
}

// Both presentations expire the same projection against the render clock.
pub(super) fn forecast(p: &Value, status: &str, s: &Selection) -> Forecast {
    let now = s.now.timestamp_micros() as f64 / 1e6;
    let reset = p["reset"].as_f64();
    if !matches!(status, "fresh" | "partial")
        || now >= p["anchor"].as_f64().unwrap_or_default() + 1800.
        || reset.is_some_and(|r| r <= now)
    {
        return Forecast::Awaiting;
    }
    if p["used"].as_f64() == Some(100.) {
        return Forecast::Full;
    }
    if p["rate"].is_null() {
        return Forecast::Insufficient;
    }
    let Some(reset) = reset else {
        return Forecast::Awaiting;
    };
    if let Some(t) = p["exhaustion"].as_f64() {
        if t <= reset && now >= t {
            return Forecast::Awaiting;
        }
        let gap = reset - t;
        if gap.abs() <= 900. {
            return Forecast::NearReset;
        }
        if gap > 0. {
            let gap = if gap >= 3600. {
                (gap / 3600.).round_ties_even() * 3600.
            } else {
                gap
            };
            return Forecast::Early {
                at: t,
                gap: span(gap, true),
            };
        }
    }
    let Some(left) = p["reset_balance"].as_f64() else {
        return Forecast::Awaiting;
    };
    let left = left.round_ties_even();
    let amount = if left == 0. {
        "less than 1%".into()
    } else {
        format!("{left}%")
    };
    Forecast::Remaining(amount)
}

fn message(p: &Value, status: &str, s: &Selection) -> String {
    match forecast(p, status, s) {
        Forecast::Awaiting => "Forecast awaiting fresh capture".into(),
        Forecast::Full => "Meter reports 100% used".into(),
        Forecast::Insufficient => "Not enough data to forecast yet.".into(),
        Forecast::NearReset => "Estimated to run out near reset.".into(),
        Forecast::Early { at, gap } => format!(
            "Estimated to run out {} · ~{gap} before reset.",
            runout(s, at)
        ),
        Forecast::Remaining(amount) => format!("About {amount} would remain at reset."),
    }
}

pub fn rows(data: &Value, status: &str, s: &Selection) -> String {
    let mut out = String::new();
    for p in values(data) {
        let cycle = p["name"] == "Cycle";
        let name = if cycle {
            "Cycle average".into()
        } else {
            label(&p["name"], "")
        };
        let span_s = p["span_seconds"].as_f64().unwrap_or_default();
        let estimated = if p["method"] == "calibrated cost" {
            " (estimated)"
        } else {
            ""
        };
        write!(out,"<p class=\"allowance-pace\"><strong title=\"{} observed\">{name} · {}{estimated}:</strong> {}</p>",
            span(span_s,false),span(span_s,cycle),message(p,status,s)).unwrap();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reevaluates_on_clock_expiry() {
        let mut selection = Selection::parse(
            &Default::default(),
            &json!({"timezone":"UTC"}),
            "2026-12-17T00:00:00Z".parse().unwrap(),
        )
        .unwrap();
        let now = selection.now.timestamp();
        let p = json!({"anchor":now,"reset":now+86400,"exhaustion":now+3600,"rate":2.0});
        assert!(message(&p, "fresh", &selection).contains("today, 01:00 UTC"));
        selection.now += chrono::Duration::minutes(30);
        assert!(message(&p, "fresh", &selection).contains("awaiting"));
        assert_eq!(span(30., false), "0m");
        assert_eq!(span(35., false), "1m");
    }
}
