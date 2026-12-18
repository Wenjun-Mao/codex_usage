mod common;
use anyhow::Result;
use common::*;
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use usage_metrics::images;

fn coverage() -> Value {
    json!({"complete":false,"artifacts_total":9,"tasks_total":6,"tasks_completed":3,"tasks_unavailable":1})
}

#[test]
fn section_and_companion_totals_match_reference() -> Result<()> {
    let (db, _root) = database()?;
    db.execute_batch("PRAGMA query_only=ON; BEGIN")?;
    let mut c = coverage();
    c["private"] = json!("not outbound");
    let (html, p) = images(&db, &filter()?, &c)?;
    assert_eq!(
        sha(&html),
        "1ea9ade80565360bf55c40beda003f4a05ee54706746d02b6d4809ad8e2935eb"
    );
    assert!(html.contains("A&amp;B &lt;script&gt;"));
    assert_eq!(p["coverage"], coverage());
    assert_eq!(
        p["summary"],
        json!({
            "operation_count":3,"output_count":2,"generate_count":1,"edit_reference_count":1,"unknown_kind_count":1,
            "attempted_count":1,"succeeded_count":1,"failed_count":1,
            "api_usd":{"exact_amount":0.0614525,"estimated_low":0.0,"estimated_high":0.0,"exact_operation_count":2,
                "estimated_operation_count":0,"unpriced_operation_count":1,"credit_equivalent_operation_count":0},
            "credits":{"exact_amount":0.77065625,"estimated_low":0.77065625,"estimated_high":0.77065625,
                "exact_operation_count":1,"estimated_operation_count":1,"unpriced_operation_count":1,
                "credit_equivalent_operation_count":1}
        })
    );
    assert_eq!(p["models"][1]["label"], "GPT Image 2.5 Sunburst");
    assert_eq!(p["models"][2]["label"], "Unresolved image model");
    assert_eq!(p["projects"][0]["project_key"], "a");
    assert_eq!(p["projects"][0]["label"], "A&B <script>");
    assert_eq!(p["projects"][0]["summary"]["operation_count"], 2);
    assert_eq!(
        p["projects"][1]["summary"]["credits"]["credit_equivalent_operation_count"],
        1
    );
    for secret in [
        "not outbound",
        "gpt-image-2.6-future",
        "call1",
        "usage_json",
        "response_usage",
    ] {
        assert!(!p.to_string().contains(secret) && !html.contains(secret));
    }
    Ok(())
}

#[test]
fn half_open_bounds_and_direct_keys_only() -> Result<()> {
    let (db, _root) = database()?;
    let mut f = filter()?;
    let t = "2026-11-01T06:00:00Z"
        .parse::<chrono::DateTime<chrono::Utc>>()?
        .timestamp_micros();
    f.start_us = Some(t);
    f.end_us = Some(t + 1);
    for (key, n) in [("alias", 0), ("new", 0), ("a", 2), ("b", 1)] {
        let keys = [key.to_string()];
        let scoped = usage_metrics::Filter {
            projects: &keys,
            ..f
        };
        let (html, p) = images(&db, &scoped, &coverage())?;
        assert_eq!(p["summary"]["operation_count"], n);
        if n == 0 {
            assert!(
                html.contains(
                    "3 complete, 2 pending, 1 unavailable task owners across 9 artifacts"
                )
            );
            assert!(html.contains("may omit earlier activity"));
        }
    }
    f.start_us = None;
    f.end_us = Some(t);
    let (empty, p) = images(&db, &f, &json!({"complete":true}))?;
    assert!(empty.contains("No image-generation activity was found"));
    assert_eq!(p["projects"], json!([]));
    f.start_us = Some(t + 1);
    f.end_us = None;
    let (unknown, _) = images(&db, &f, &Value::Null)?;
    assert!(unknown.contains("coverage is incomplete"));
    Ok(())
}

fn single(db: &Connection, evidence: Value) -> Result<Value> {
    db.execute(
        "UPDATE ledger_image_events SET evidence_json=? WHERE image_event_id=1",
        [evidence],
    )?;
    let (_, p) = images(
        db,
        &usage_metrics::Filter {
            start_us: None,
            end_us: None,
            ..filter()?
        },
        &coverage(),
    )?;
    Ok(p)
}

#[test]
fn evidence_priority_signed_versions_conflicts_and_unresolved_identity() -> Result<()> {
    let (db, _root) = database()?;
    db.execute(
        "DELETE FROM ledger_image_events WHERE image_event_id<>1",
        [],
    )?;
    let e = |name: &str, src: &str, rank: &str| json!({"raw_identity":name,"source":src,"confidence":rank});
    let flare = e("GPT-IMAGE-2.5-FLARE", "response_usage", "low");
    let sun = e("gpt-image-2.5-sunburst", "tool_invocation", "exact");
    let two = e("gpt-image-2", "response_usage", "high");
    let unknown = e("gpt-image-2.55", "response_usage", "exact");
    let signed = json!({"raw_identity":"gpt-image","source":"signed_c2pa","confidence":"high","version":"2.5"});
    let old = json!({"raw_identity":"gpt-image","source":"signed_c2pa","confidence":"high","version":"2.0"});
    for (evidence, label, priced) in [
        (json!([signed]), "GPT Image 2.5", true),
        (json!([old]), "GPT Image 2", true),
        (json!([signed, flare]), "GPT Image 2.5 Flare", true),
        (json!([sun, flare]), "GPT Image 2.5 Flare", false),
        (json!([flare, two]), "GPT Image 2", false),
        (json!([unknown, two]), "Unresolved image model", false),
        (json!([sun, old]), "GPT Image 2.5 Sunburst", false),
        (json!([]), "Unresolved image model", false),
    ] {
        let p = single(&db, evidence)?;
        assert_eq!(p["models"][0]["label"], label);
        for metric in ["api_usd", "credits"] {
            assert_eq!(
                p["summary"][metric]["unpriced_operation_count"],
                u64::from(!priced)
            );
        }
    }
    Ok(())
}

#[test]
fn effective_instant_observed_zero_and_incomplete_categories() -> Result<()> {
    let (db, _root) = database()?;
    db.execute(
        "DELETE FROM ledger_image_events WHERE image_event_id<>1",
        [],
    )?;
    let event =
        json!([{"raw_identity":"gpt-image-2","source":"response_usage","confidence":"exact"}]);
    let at = "2026-09-12T00:00:00Z"
        .parse::<chrono::DateTime<chrono::Utc>>()?
        .timestamp_micros();
    db.execute("UPDATE ledger_image_events SET timestamp_us=?", [at - 1])?;
    let p = single(&db, event.clone())?;
    assert_eq!(p["summary"]["api_usd"]["unpriced_operation_count"], 1);
    let zero = json!({"text_input_tokens":0,"cached_text_input_tokens":0,"text_output_tokens":0,
        "image_input_tokens":0,"cached_image_input_tokens":0,"image_output_tokens":0});
    db.execute(
        "UPDATE ledger_image_events SET timestamp_us=?,usage_json=?",
        params![at, zero],
    )?;
    let p = single(&db, event.clone())?;
    assert_eq!(p["summary"]["api_usd"]["exact_operation_count"], 1);
    assert_eq!(p["summary"]["credits"]["exact_amount"], 0.0);
    for key in zero.as_object().unwrap().keys() {
        let mut missing = zero.clone();
        missing[key] = Value::Null;
        db.execute("UPDATE ledger_image_events SET usage_json=?", [missing])?;
        let p = single(&db, event.clone())?;
        assert_eq!(
            p["summary"]["api_usd"]["exact_operation_count"],
            u64::from(key == "text_output_tokens")
        );
        assert_eq!(p["summary"]["credits"]["unpriced_operation_count"], 1);
    }
    Ok(())
}

#[test]
fn full_arrays_for_companion_to_issue_handles_and_limit() -> Result<()> {
    let (db, _root) = database()?;
    for id in 10..40 {
        db.execute(
            "INSERT INTO ledger_projects VALUES (?1,'project'||?1,'','[]','')",
            [id],
        )?;
        db.execute(
            "INSERT INTO ledger_image_events VALUES (?1,1,'call'||?1,'',1793512800000000,
            't','t','root','turn',?1,'unknown','attempted',0,null,null,'','','','','','[]','{}')",
            [id],
        )?;
    }
    let (html, p) = images(&db, &filter()?, &coverage())?;
    assert_eq!(p["projects"].as_array().unwrap().len(), 32);
    assert_eq!(html.matches("class=\"image-activity-project\"").count(), 32);
    assert_eq!(p["projects"][1]["label"], "Unassigned");
    assert_eq!(p["summary"]["operation_count"], 33);
    Ok(())
}
