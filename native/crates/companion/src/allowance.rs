//! Account-wide v1 fields only. Never serialize the engine report, raw
//! observations, provenance, or probe diagnostics into a companion response.
use crate::contract::{identifier, scalar_fields, stamp};
use anyhow::Result;
use chrono::{DateTime, Utc};
use rusqlite::Connection;
use serde_json::{Value, json};
use usage_account::{Engine, Snapshot};

pub fn allowance(db: &Connection, status: &Value, now: DateTime<Utc>) -> Result<Value> {
    let snapshot = Snapshot {
        connection: db,
        file_id: "",
        revision: status["ledger_revision"].as_i64().unwrap(),
        complete: status["coverage"]["complete"] == true,
        now: now.timestamp(),
    };
    Engine::default().visit(snapshot, |a| {
        Ok(project(a.report(), now.timestamp_micros() as f64 / 1e6))
    })
}

fn code(v: &Value) -> &str {
    v.as_str().filter(|s| identifier(s)).unwrap_or("")
}

fn bucket(v: &Value) -> Value {
    json!({"timestamp":stamp(&v["timestamp"]),"limit_id":code(&v["limit_id"]),
        "slot":code(&v["slot"]),"plan":code(&v["plan"]),"used_percent":v["used_percent"],
        "duration_minutes":v["duration_minutes"],"resets_at":v["resets_at"]})
}

fn window(v: &Value) -> Value {
    if v.is_null() {
        return Value::Null;
    }
    let mut w = scalar_fields(
        v,
        "duration_minutes completed fully_priced coverage_complete",
    );
    w["limit_id"] = code(&v["limit_id"]).into();
    w["plan"] = code(&v["plan"]).into();
    w["start"] = stamp(&v["start"]).into();
    w["end"] = stamp(&v["end"]).into();
    let estimate = &v["estimate"];
    w["estimate"] = json!({"value":estimate["value"],"confidence":estimate["confidence"]});
    w
}

fn pace_state(p: &Value, probe: &Value, now: f64) -> &'static str {
    let reset = p["reset"].as_f64();
    if !matches!(probe.as_str(), Some("fresh" | "partial"))
        || p["anchor"].as_f64().is_none_or(|a| now >= a + 1800.)
        || reset.is_some_and(|t| now >= t)
    {
        "awaiting"
    } else if p["used"].as_f64() == Some(100.) {
        "reported full"
    } else if p["rate"].is_null() {
        "unmeasurable"
    } else if reset.is_none() {
        "missing reset"
    } else if p["exhaustion"].as_f64().is_some_and(|e| now >= e) {
        "awaiting"
    } else {
        "ready"
    }
}

fn pace(p: &Value, probe: &Value, now: f64) -> Value {
    let mut row = scalar_fields(
        p,
        "duration_minutes span_seconds observations rate anchor reset used
        exhaustion reset_balance cost coverage_complete unpriced_tokens",
    );
    row["limit_id"] = code(&p["limit_id"]).into();
    // The account engine generates these three from fixed vocabularies.
    for k in ["name", "reason", "method"] {
        row[k] = p[k].clone();
    }
    row["state"] = pace_state(p, probe, now).into();
    let r = &p["reference"];
    row["reference"] = if r.is_object() {
        json!({"value":r["value"],"start":stamp(&r["start"]),"end":stamp(&r["end"]),
            "previous":r["previous"],"confidence":r["confidence"]})
    } else {
        Value::Null
    };
    row
}

fn credits(v: &Value) -> Value {
    let mut c = scalar_fields(v, "has_credits unlimited");
    c["balance"] = v["balance"]
        .as_str()
        .filter(|s| s.len() <= 100 && s.parse::<f64>().is_ok_and(f64::is_finite))
        .into();
    c["freshness"] = v["freshness"].clone();
    c["observed_at"] = if v.is_object() {
        stamp(&v["observed_at"]).into()
    } else {
        Value::Null
    };
    c
}

fn array(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

fn project(report: &Value, now: f64) -> Value {
    let s = &report["status"];
    let probe = &s["probe_status"];
    let buckets: Vec<_> = array(&s["active_buckets"]).iter().map(bucket).collect();
    let history = array(&report["history"]);
    let paces: Vec<_> = array(&report["paces"])
        .iter()
        .flat_map(array)
        .map(|p| pace(p, probe, now))
        .collect();
    json!({"scope":"account-wide","plan":code(&s["plan"]),"buckets":buckets,
        "probe_status":probe,"last_observed_at":stamp(&s["last_observed_at"]),
        "credits":credits(&s["credits"]),"headline":window(&report["headline"]),
        "headline_previous":report["headline_previous"],"paces":paces,
        "history":history.iter().take(50).map(window).collect::<Vec<_>>(),
        "history_truncated":history.len()>50})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pace_clock_and_redaction() {
        let mut p = json!({"anchor":0,"rate":1,"used":90,"reset":3000,"exhaustion":1000,
            "reference":{"plan":"PRIVATE","value":3},"movement":"PRIVATE"});
        let fresh = json!("fresh");
        assert_eq!(pace_state(&p, &fresh, 999.), "ready");
        assert_eq!(pace_state(&p, &fresh, 1000.), "awaiting");
        p["used"] = 100.into();
        assert_eq!(pace_state(&p, &fresh, 1000.), "reported full");
        assert_eq!(pace_state(&p, &fresh, 1800.), "awaiting");
        let report = json!({"status":{"probe_status":"stale","diagnostics":"PRIVATE",
            "credits":{"balance":"PRIVATE"},"active_buckets":[{"plan":"/PRIVATE","reset_credits":"PRIVATE"}]},
            "paces":[[p]],"history":vec![json!({"points":["PRIVATE"]});51]});
        let value = project(&report, 100.);
        assert!(!value.to_string().contains("PRIVATE"));
        assert_eq!(value["paces"][0]["state"], "awaiting");
        assert_eq!(value["history_truncated"], true);
        assert_eq!(value["history"].as_array().unwrap().len(), 50);
    }
}
