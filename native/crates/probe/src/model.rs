use chrono::{DateTime, Datelike, SecondsFormat, Timelike, Utc};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Observation {
    pub timestamp: String,
    pub limit_id: String,
    pub slot: String,
    pub plan: String,
    pub used_percent: f64,
    pub duration_minutes: Option<i64>,
    pub resets_at: Option<i64>,
    pub reset_credits: Option<i64>,
}

pub(crate) fn identifier(s: &str) -> &str {
    if s.len() <= 80
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
    {
        s
    } else {
        ""
    }
}

pub(crate) fn integer(v: &Value) -> Option<i64> {
    let n = v.as_f64()?;
    (n.fract() == 0.0 && (0.0..(i64::MAX as f64)).contains(&n)).then_some(n as i64)
}

pub fn stamp(time: DateTime<Utc>) -> String {
    let format = if time.timestamp_subsec_micros() == 0 {
        SecondsFormat::Secs
    } else {
        SecondsFormat::Micros
    };
    time.to_rfc3339_opts(format, false)
}

fn normalize(raw: &str) -> Option<String> {
    let time = DateTime::parse_from_rfc3339(raw).ok()?.to_utc();
    if !(1..=9999).contains(&time.year()) || time.nanosecond() >= 1_000_000_000 {
        return None;
    }
    Some(stamp(time))
}

pub(crate) fn field<'a>(v: &'a Value, camel: &str, snake: &str) -> &'a Value {
    v.get(camel).unwrap_or(&v[snake])
}

impl Observation {
    pub fn valid(&self) -> bool {
        !self.limit_id.is_empty()
            && identifier(&self.limit_id) == self.limit_id
            && identifier(&self.plan) == self.plan
            && matches!(self.slot.as_str(), "primary" | "secondary")
            && (0.0..=100.0).contains(&self.used_percent)
            && self.duration_minutes.is_none_or(|n| n > 0)
            && self
                .resets_at
                .is_none_or(|n| (0..=253402300799).contains(&n))
            && self.reset_credits.is_none_or(|n| n >= 0)
            && normalize(&self.timestamp).as_deref() == Some(&self.timestamp)
    }

    // Match json.dumps(asdict(point), sort_keys=True), including float spelling
    // and spaces. All strings here have already passed the ASCII allowlist.
    pub fn canonical(&self, recovered: bool) -> String {
        fn number(v: Option<i64>) -> String {
            v.map_or_else(|| "null".into(), |n| n.to_string())
        }
        let time = if recovered {
            String::new()
        } else {
            format!(r#", "timestamp": "{}""#, self.timestamp)
        };
        let used = Value::from(self.used_percent).to_string();
        let used = if let Some((mantissa, exp)) = used.split_once('e') {
            format!(
                "{mantissa}e{:+03}",
                exp.parse::<i32>().expect("finite exponent")
            )
        } else if self.used_percent > 0.0 && self.used_percent < 1e-4 {
            // serde_json may use fixed notation at 1e-5. Keep its shortest
            // round-trip digits but switch notation at Python's cutoff.
            let fraction = &used[2..];
            let digits = fraction.trim_start_matches('0');
            let exp = fraction.len() - digits.len() + 1;
            let dot = if digits.len() > 1 { "." } else { "" };
            format!("{}{dot}{}e-{exp:02}", &digits[..1], &digits[1..])
        } else {
            used
        };
        format!(
            r#"{{"duration_minutes": {}, "limit_id": "{}", "plan": "{}", "reset_credits": {}, "resets_at": {}, "slot": "{}"{time}, "used_percent": {used}}}"#,
            number(self.duration_minutes),
            self.limit_id,
            self.plan,
            number(self.reset_credits),
            number(self.resets_at),
            self.slot,
        )
    }

    pub fn key(&self, recovered: bool) -> String {
        let prefix = if recovered { "recovered:" } else { "" };
        format!("{prefix}{:x}", Sha256::digest(self.canonical(recovered)))
    }
}

pub(crate) fn rollout(event: &Value) -> Vec<Observation> {
    let payload = &event["payload"];
    if event["type"] != "event_msg"
        || payload["type"] != "token_count"
        || !payload["rate_limits"].is_object()
    {
        return vec![];
    }
    let Some(time) = crate::event_time(&event["timestamp"]).map(stamp) else {
        return vec![];
    };
    observations(&payload["rate_limits"], &time, "")
}

pub(crate) fn observations(value: &Value, time: &str, plan: &str) -> Vec<Observation> {
    let mut points = Vec::new();
    let reset_credits = integer(&value["rateLimitResetCredits"]["availableCount"]);
    let mut collect = |key: &str, bucket: &Value| {
        let id = identifier(field(bucket, "limitId", "limit_id").as_str().unwrap_or(""));
        let id = if id.is_empty() { identifier(key) } else { id };
        if id.is_empty() {
            return;
        }
        let own_plan = identifier(
            field(bucket, "planType", "plan_type")
                .as_str()
                .unwrap_or(""),
        );
        for slot in ["primary", "secondary"] {
            let window = &bucket[slot];
            let Some(used) = field(window, "usedPercent", "used_percent")
                .as_f64()
                .filter(|n| (0.0..=100.0).contains(n))
            else {
                continue;
            };
            points.push(Observation {
                timestamp: time.into(),
                limit_id: id.into(),
                slot: slot.into(),
                plan: if own_plan.is_empty() { plan } else { own_plan }.into(),
                used_percent: used,
                duration_minutes: integer(field(window, "windowDurationMins", "window_minutes"))
                    .filter(|n| *n > 0),
                resets_at: integer(field(window, "resetsAt", "resets_at"))
                    .filter(|n| *n <= 253402300799),
                reset_credits,
            });
        }
    };
    if let Some(buckets) = value["rateLimitsByLimitId"].as_object() {
        for (key, bucket) in buckets.iter().take(64) {
            collect(key, bucket);
        }
    } else {
        collect("codex", value.get("rateLimits").unwrap_or(value));
    }
    points
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn matches_legacy_keys() {
        let points = rollout(
            &json!({"type":"event_msg","timestamp":"2026-09-20T19:00:00-05:00",
            "payload":{"type":"token_count","rate_limits":{"plan_type":"pro","primary":{
                "used_percent":31,"window_minutes":10080,"resets_at":2000000000}}}}),
        );
        assert_eq!(
            points[0].key(false),
            "d92be3e406bda111bffcabe8d9463cab32c6dabe6611f46f587b7b5d8fcf2a1d"
        );
        assert_eq!(
            points[0].key(true),
            "recovered:5eafe76e71128764e0d4864b7d48f3e25e486a4002b760b077d196dad8a58d0d"
        );
        assert_eq!(
            normalize("2026-01-01T10:20:30.121314159Z").unwrap(),
            "2026-01-01T10:20:30.121314+00:00"
        );
        assert!(normalize("2026-01-01T10:20:30").is_none());
    }

    #[test]
    fn never_turn_malformed_data_into_zero() {
        for val in [json!(-1), json!(101), json!(true), json!("50"), Value::Null] {
            assert!(observations(&json!({"primary":{"usedPercent":val}}), "", "").is_empty());
        }
        let readings = observations(
            &json!({"rateLimitResetCredits":{"availableCount":2},
            "rateLimitsByLimitId":{"bad/id":{"primary":{"usedPercent":1}},
            "other":{"planType":"not allowed","secondary":{"usedPercent":1e-7,
                "windowDurationMins":0,"resetsAt":253402300800_i64}}}}),
            "",
            "pro",
        );
        assert_eq!(readings.len(), 1);
        let p = &readings[0];
        assert_eq!(p.plan, "pro");
        assert_eq!(
            (p.reset_credits, p.duration_minutes, p.resets_at),
            (Some(2), None, None)
        );
        assert!(p.canonical(true).contains("1e-07"));
        for (used, spelling) in [
            (1e-4, "0.0001"),
            (1e-5, "1e-05"),
            (1.23456e-5, "1.23456e-05"),
        ] {
            let points = observations(&json!({"primary":{"usedPercent":used}}), "", "pro");
            assert!(
                points[0]
                    .canonical(false)
                    .ends_with(&format!("{spelling}}}"))
            );
        }
    }
}
