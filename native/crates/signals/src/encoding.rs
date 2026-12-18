//! Python's json.dumps(sort_keys=True) is part of the response identity contract.
use chrono::{DateTime, NaiveDateTime, SecondsFormat, Utc};
use serde_json::Value;
use std::fmt::Write;

pub fn text(value: &Value) -> &str {
    value.as_str().unwrap_or("")
}

pub fn time(value: &Value) -> Option<DateTime<Utc>> {
    let parsed = if let Some(n) = value.as_f64() {
        let micros = if n > 2_000_000_000.0 {
            n * 1e3
        } else {
            n * 1e6
        };
        DateTime::from_timestamp_micros(micros.round_ties_even() as i64)?
    } else {
        let s = text(value);
        if let Ok(at) = s.parse::<DateTime<Utc>>() {
            at
        } else {
            NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f")
                .ok()?
                .and_utc()
        }
    };
    DateTime::from_timestamp_micros(parsed.timestamp_micros())
}

pub fn iso(at: DateTime<Utc>) -> String {
    let precision = if at.timestamp_subsec_micros() == 0 {
        SecondsFormat::Secs
    } else {
        SecondsFormat::Micros
    };
    at.to_rfc3339_opts(precision, false)
}

pub fn millis(value: &Value) -> Option<f64> {
    if let Some(n) = value.as_f64() {
        return Some(n);
    }
    let at = text(value).parse::<DateTime<Utc>>().ok()?;
    Some((at.timestamp_micros() as f64 / 1e6) * 1e3)
}

pub fn dump(value: &Value, compact: bool) -> String {
    let mut result = String::new();
    encode(&mut result, value, compact);
    result
}

fn encode(dst: &mut String, value: &Value, compact: bool) {
    let comma = if compact { "," } else { ", " };
    match value {
        Value::Array(a) => {
            dst.push('[');
            for (i, v) in a.iter().enumerate() {
                if i != 0 {
                    dst.push_str(comma)
                }
                encode(dst, v, compact)
            }
            dst.push(']')
        }
        Value::Object(o) => {
            dst.push('{');
            let mut keys: Vec<_> = o.keys().collect();
            keys.sort_unstable();
            for (i, k) in keys.into_iter().enumerate() {
                if i != 0 {
                    dst.push_str(comma)
                }
                quote(dst, k);
                dst.push_str(if compact { ":" } else { ": " });
                encode(dst, &o[k], compact)
            }
            dst.push('}')
        }
        Value::String(s) => quote(dst, s),
        Value::Number(n) if n.is_f64() => {
            let x = n.as_f64().unwrap();
            if x != 0.0 && !(1e-4..1e16).contains(&x.abs()) {
                let s = format!("{x:e}");
                let (m, e) = s.split_once('e').unwrap();
                write!(dst, "{m}e{:+03}", e.parse::<i32>().unwrap()).unwrap();
            } else {
                write!(dst, "{x:?}").unwrap()
            }
        }
        _ => write!(dst, "{value}").unwrap(),
    }
}

fn quote(dst: &mut String, s: &str) {
    let escaped = serde_json::to_string(s).unwrap();
    for c in escaped.encode_utf16() {
        if c < 127 {
            dst.push(c as u8 as char)
        } else {
            write!(dst, "\\u{c:04x}").unwrap()
        }
    }
}
