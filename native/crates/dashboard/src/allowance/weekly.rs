//! A compact header for one current weekly limit. No additional reads or
//! actions: the existing exact readings are the body of the disclosure.
use super::Layout;
use super::pace::{Forecast, forecast, span};
use super::time::{at, percent, reset_label, values};
use chrono::Duration;
use serde_json::Value;
use usage_query::Selection;

const WEEK: i64 = 7 * 24 * 60;

fn warning(text: &str) -> String {
    format!(r#"<span class="cu-allowance-alert">{text}</span>"#)
}

fn daily(rows: &Value, bucket: &Value, s: &Selection) -> String {
    let unavailable = "Daily pace unavailable";
    let mut daily = values(rows).iter().filter(|p| p["name"] == "Daily");
    let Some(p) = daily.next() else {
        return unavailable.into();
    };
    // The account engine pairs rows by bucket index. A different observation
    // (even from the same limit) cannot predict this reading's reset.
    if daily.next().is_some()
        || !bucket["limit_id"].is_string()
        || p["limit_id"] != bucket["limit_id"]
        || p["duration_minutes"] != WEEK
        || p["used"].as_f64() != bucket["used_percent"].as_f64()
        || p["reset"] != bucket["resets_at"]
        || p["anchor"].as_f64()
            != at(&bucket["timestamp"], s.timezone).map(|d| d.timestamp_micros() as f64 / 1e6)
    {
        return unavailable.into();
    }
    let result = forecast(p, "fresh", s);
    let Some(observed) = p["span_seconds"]
        .as_f64()
        .filter(|v| *v > 0. && *v <= 86400.)
    else {
        return unavailable.into();
    };
    let pace = match p["method"].as_str() {
        Some("calibrated cost") if p["coverage_complete"] == true => "Est. daily pace",
        Some("direct meter") => "Daily pace",
        _ => return unavailable.into(),
    };
    let basis = format!("{pace} ({})", span(observed, false));
    match result {
        Forecast::Awaiting => "Forecast awaiting fresh capture".into(),
        Forecast::Full => warning("Meter reports 100% used"),
        Forecast::Insufficient => unavailable.into(),
        Forecast::NearReset => warning(&format!("{basis}: may run out near reset")),
        Forecast::Early { gap, .. } => warning(&format!("{basis}: may run out ~{gap} early")),
        Forecast::Remaining(left) => format!("{basis}: {left} left at reset"),
    }
}

pub(super) fn summary(
    bucket: &Value,
    paces: &Value,
    state: &str,
    s: &Selection,
    remaining: f64,
    meter: &str,
    layout: Layout,
) -> Option<String> {
    if state != "fresh" || bucket["duration_minutes"] != WEEK {
        return None;
    }
    let observed = at(&bucket["timestamp"], s.timezone)?;
    let reset = at(&bucket["resets_at"], s.timezone)?;
    if observed > s.now
        || s.now.signed_duration_since(observed) > Duration::hours(1)
        || reset <= s.now
    {
        return None;
    }
    let left = percent(remaining);
    let title = if layout == Layout::Companion {
        format!(
            r#" title="{}""#,
            reset_label(&bucket["resets_at"], s.timezone)
        )
    } else {
        String::new()
    };
    let when = reset.to_rfc3339();
    let short = reset.format("%b %-d, %H:%M %Z");
    let note = daily(paces, bucket, s);
    // The shared host builds its summary label from the adjacent text nodes.
    let gap = if layout == Layout::Shared { "" } else { "\n" };
    let value = format!(
        r#"<span class="cu-allowance-value"><span>Weekly allowance</span><strong>{left}% left</strong></span>"#
    );
    let track =
        format!(r#"<span class="cu-allowance-track">{meter}<span>Account-wide</span></span>"#);
    let detail = format!(
        r#"<span class="cu-allowance-detail"><strong>Resets <time datetime="{when}"{title}>{short}</time></strong><span>{note}</span></span>"#
    );
    Some(format!(
        r#"<summary class="cu-allowance">{value}{gap}{track}{gap}{detail}{gap}<span class="cu-allowance-chevron" aria-hidden="true"></span></summary>"#
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample() -> (Selection, Value) {
        let timestamp = "2026-12-18T19:30:00Z";
        let s = Selection::parse(
            &Default::default(),
            &json!({"timezone":"America/Toronto"}),
            timestamp.parse().unwrap(),
        )
        .unwrap();
        let now = s.now.timestamp();
        let reset = now + 88 * 3600;
        let weekly = json!({"limit_id":"codex", "duration_minutes":WEEK,
            "timestamp":timestamp, "used_percent":32., "resets_at":reset});
        let p = json!({"name":"Daily", "limit_id":"codex", "duration_minutes":WEEK,
            "method":"direct meter", "anchor":now, "reset":reset, "used":32.,
            "span_seconds":21600, "rate":1., "exhaustion":now+68*3600,
            "reset_balance":-20., "coverage_complete":false});
        let data = json!({"status":{"probe_status":"fresh","active_buckets":[weekly]},
            "paces":[[{"name":"Recent"}, p, {"name":"Cycle"}]]});
        (s, data)
    }

    use super::super::buckets;

    #[test]
    fn shared_week_keeps_the_meter_and_observations_without_a_duplicate_timestamp_label() {
        let (s, data) = sample();
        let shared = buckets(&data, &s, Layout::Shared).unwrap();
        let companion = buckets(&data, &s, Layout::Companion).unwrap();
        let (head, detail) = shared.split_once("</summary>").unwrap();
        assert!(head.contains("68% left") && head.contains("<time datetime="));
        assert!(!head.contains('\n'));
        assert!(!head.contains(" title="));
        assert_eq!(shared.matches("<meter ").count(), 1);
        assert_eq!(detail, companion.split_once("</summary>").unwrap().1);
        assert!(companion.contains(" title="));
    }

    #[test]
    fn weekly_opens_in_place_with_the_same_single_meter_and_detailed_evidence() {
        let (s, data) = sample();
        let classic = buckets(&data, &s, Layout::Expanded).unwrap();
        let html = buckets(&data, &s, Layout::Companion).unwrap();
        assert!(!classic.contains("<details"));
        assert!(html.starts_with(r#"<details class="allowance-bucket cu-week"><summary"#));
        assert!(
            html.contains("68% left") && html.contains("Daily pace (6h): may run out ~20h early")
        );
        assert_eq!(html.matches("<meter ").count(), 1);
        assert!(!html.contains("command:"));
        let (header, detail) = html.split_once("</summary>").unwrap();
        let (before, after) = classic.split_once("<meter ").unwrap();
        let (meter, rest) = after.split_once("</meter>").unwrap();
        assert!(header.contains(&format!("<meter {meter}</meter>")));
        let inner = before
            .strip_prefix(r#"<div class="allowance-bucket">"#)
            .unwrap();
        assert_eq!(
            detail,
            format!("{inner}{}</details>", rest.strip_suffix("</div>").unwrap())
        );
    }

    #[test]
    fn summaries_never_displace_other_limits_or_stale_evidence() {
        let (s, data) = sample();
        for value in ["partial", "stale", "unavailable"] {
            let mut example = data.clone();
            example["status"]["probe_status"] = json!(value);
            assert_eq!(
                buckets(&example, &s, Layout::Companion).unwrap(),
                buckets(&example, &s, Layout::Expanded).unwrap()
            );
        }
        for (key, value) in [
            ("duration_minutes", json!(300)),
            ("timestamp", json!("2026-12-18T19:31:00Z")),
            ("timestamp", json!("2026-12-18T18:29:59Z")),
            ("resets_at", Value::Null),
            ("resets_at", json!(s.now.timestamp())),
        ] {
            let mut example = data.clone();
            example["status"]["active_buckets"][0][key] = value;
            assert_eq!(
                buckets(&example, &s, Layout::Companion).unwrap(),
                buckets(&example, &s, Layout::Expanded).unwrap()
            );
        }
        let weekly = &data["status"]["active_buckets"][0];
        for limits in [
            json!([]),
            json!([weekly, weekly]),
            json!([weekly,{"duration_minutes":300,"used_percent":1}]),
        ] {
            let mut example = data.clone();
            example["status"]["active_buckets"] = limits;
            assert_eq!(
                buckets(&example, &s, Layout::Companion).unwrap(),
                buckets(&example, &s, Layout::Expanded).unwrap()
            );
        }
    }

    #[test]
    fn daily_pace_requires_one_matching_row_and_evidence_for_cost_estimates() {
        let (s, mut data) = sample();
        for (key, value) in [
            ("limit_id", json!("other")),
            ("duration_minutes", json!(300)),
            ("anchor", json!(s.now.timestamp() - 1)),
            ("used", json!(70.)),
            ("reset", Value::Null),
            ("method", json!("calibrated cost")),
            ("span_seconds", json!(90000)),
        ] {
            let mut example = data.clone();
            example["paces"][0][1][key] = value;
            assert!(
                buckets(&example, &s, Layout::Companion)
                    .unwrap()
                    .contains("Daily pace unavailable")
            );
        }
        let row = &data["paces"][0][1];
        for rows in [json!([]), json!([row, row])] {
            let mut example = data.clone();
            example["paces"][0] = rows;
            assert!(
                buckets(&example, &s, Layout::Companion)
                    .unwrap()
                    .contains("Daily pace unavailable")
            );
        }
        let p = &mut data["paces"][0][1];
        p["method"] = json!("calibrated cost");
        p["coverage_complete"] = json!(true);
        p["exhaustion"] = json!(s.now.timestamp() + 136 * 3600);
        p["reset_balance"] = json!(24.);
        let report = buckets(&data, &s, Layout::Companion).unwrap();
        assert!(report.contains("Est. daily pace (6h): 24% left at reset"));
        assert!(report.contains("About 24% would remain at reset."));
    }

    #[test]
    fn summary_and_detail_agree_through_forecast_expiry_and_reset() {
        let (mut s, mut data) = sample();
        let now = s.now.timestamp();
        let bucket = &mut data["status"]["active_buckets"][0];
        bucket["resets_at"] = json!(now + 3600);
        data["paces"][0][1]["reset"] = json!(now + 3600);
        data["paces"][0][1]["exhaustion"] = json!(now + 3500);
        let near = buckets(&data, &s, Layout::Companion).unwrap();
        assert_eq!(near.matches("run out near reset").count(), 2);
        s.now += Duration::minutes(30);
        let expired = buckets(&data, &s, Layout::Companion).unwrap();
        let (header, detail) = expired.split_once("</summary>").unwrap();
        assert!(header.contains("Forecast awaiting fresh capture"));
        assert!(detail.contains("Daily · 6h:</strong> Forecast awaiting fresh capture"));
        assert!(!expired.contains("run out near reset"));
        s.now += Duration::minutes(30);
        assert_eq!(
            buckets(&data, &s, Layout::Companion).unwrap(),
            buckets(&data, &s, Layout::Expanded).unwrap()
        );
    }

    #[test]
    fn tiny_remaining_is_never_rounded_to_zero() {
        let (s, mut data) = sample();
        data["status"]["active_buckets"][0]["used_percent"] = json!(99.999);
        let html = buckets(&data, &s, Layout::Companion).unwrap();
        assert!(html.contains("&lt;0.01% left") && html.contains("&lt;0.01% remaining"));
    }
}
