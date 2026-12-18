use chrono::{DateTime, Datelike, NaiveDate, NaiveDateTime, Timelike, Utc};
use serde_json::Value;

/// The same event clock is used for token accounting, in-stream quota and
/// historical endpoint recovery. Canonical keys have microsecond precision.
pub fn event_time(value: &Value) -> Option<DateTime<Utc>> {
    let time = if let Some(n) = value.as_f64() {
        let seconds = if n > 2_000_000_000.0 { n / 1000.0 } else { n };
        // Avoid the extra rounding from multiplying a large epoch by 1e6.
        let micros = (seconds.trunc() as i64)
            .checked_mul(1_000_000)?
            .checked_add((seconds.fract() * 1e6).round_ties_even() as i64)?;
        DateTime::from_timestamp_micros(micros)?
    } else {
        let s = value.as_str()?;
        DateTime::parse_from_rfc3339(s)
            .map(|d| d.to_utc())
            .or_else(|_| {
                NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f").map(|d| d.and_utc())
            })
            .or_else(|_| {
                NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S%.f").map(|d| d.and_utc())
            })
            .or_else(|_| {
                NaiveDate::parse_from_str(s, "%Y-%m-%d")
                    .map(|d| d.and_time(Default::default()).and_utc())
            })
            .ok()?
    };
    if !(1..=9999).contains(&time.year()) || time.nanosecond() >= 1_000_000_000 {
        return None;
    }
    DateTime::from_timestamp_micros(time.timestamp_micros())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::rollout;
    use serde_json::json;

    #[test]
    fn one_observation_across_rollout_encodings() {
        let event = |v: Value| {
            json!({"timestamp":v,"type":"event_msg","payload":{
            "type":"token_count","rate_limits":{"primary":{"used_percent":25,"window_minutes":300}}}})
        };
        let reference = rollout(&event(json!("2026-10-08T08:00:00-04:00")));
        assert_eq!(reference.len(), 1);
        for v in [
            json!(1791460800000_i64),
            json!(1791460800),
            json!("2026-10-08T12:00:00"),
        ] {
            let observations = rollout(&event(v));
            assert_eq!(observations.len(), 1);
            for recovered in [true, false] {
                assert_eq!(observations[0].key(recovered), reference[0].key(recovered));
            }
        }
        for bad in [Value::Null, json!(true), json!("oops"), json!(1e35)] {
            assert!(rollout(&event(bad)).is_empty());
        }
    }
}
