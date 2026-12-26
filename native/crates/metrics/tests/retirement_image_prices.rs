//! Valuation only: the synthetic ledger already contains the image receipts.
use anyhow::Result;
use chrono::{DateTime, Utc};
use rusqlite::params;
use serde_json::json;
use usage_metrics::{Filter, images};

#[test]
fn exact_image_charges_and_equivalent_credits_do_not_cross_the_effective_boundary() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = usage_ledger::open_writer(&dir.path().join("private/test.db"))?;
    db.execute_batch(include_str!("fixture.sql"))?;
    let at = "2026-09-12T00:00:00Z"
        .parse::<DateTime<Utc>>()?
        .timestamp_micros();
    let complete = json!({
        "text_input_tokens":1_000_000,"cached_text_input_tokens":1_000_000,
        "text_output_tokens":1_000_000,"image_input_tokens":1_000_000,
        "cached_image_input_tokens":1_000_000,"image_output_tokens":1_000_000,
        "total_tokens":6_000_000
    });
    let partial = json!({"text_input_tokens":1,"cached_text_input_tokens":0,
        "image_input_tokens":0,"cached_image_input_tokens":0,"image_output_tokens":1});
    let two = json!({"source":"response_usage","confidence":"exact","raw_identity":"gpt-image-2"});
    let sun = json!({"source":"response_usage","confidence":"exact","raw_identity":"gpt-image-2.5-sunburst"});
    for (us, evidence, usage, api, exact, equivalent) in [
        (at - 1, json!([two]), &complete, None, None, None),
        (
            at,
            json!([two]),
            &complete,
            Some(46.25),
            Some(1406.25),
            None,
        ),
        (
            at,
            json!([sun]),
            &complete,
            Some(46.25),
            None,
            Some(1406.25),
        ),
        (at, json!([two]), &partial, Some(0.000035), None, None),
        (at, json!([two, sun]), &complete, None, None, None),
    ] {
        let tx = db.unchecked_transaction()?;
        let stamp = DateTime::from_timestamp_micros(us).unwrap().to_rfc3339();
        tx.execute(
            "update ledger_image_events set timestamp_us=?,timestamp=?,evidence_json=?,usage_json=?
            where image_event_id=1",
            params![us, stamp, evidence, usage],
        )?;
        let filter = Filter {
            start_us: Some(us),
            end_us: Some(us + 1),
            timezone: chrono_tz::UTC,
            projects: &[],
            transitions: false,
            theme: "day",
            scope: "receipts",
        };
        let (_, payload) = images(&tx, &filter, &json!({"complete":true}))?;
        let totals = &payload["summary"];
        assert_eq!(totals["operation_count"], 1);
        assert_eq!(totals, &payload["models"][0]["summary"]);
        assert_eq!(totals, &payload["projects"][0]["summary"]);
        for (metric, amount, estimate) in [("api_usd", api, None), ("credits", exact, equivalent)] {
            let row = &totals[metric];
            assert_eq!(row["exact_operation_count"], u64::from(amount.is_some()));
            assert_eq!(
                row["unpriced_operation_count"],
                u64::from(amount.is_none() && estimate.is_none())
            );
            assert_eq!(
                row["estimated_operation_count"],
                u64::from(estimate.is_some())
            );
            assert_eq!(
                row["credit_equivalent_operation_count"],
                u64::from(estimate.is_some())
            );
            assert_eq!(row["estimated_low"], estimate.unwrap_or(0.));
            assert_eq!(row["estimated_high"], estimate.unwrap_or(0.));
            assert!((row["exact_amount"].as_f64().unwrap() - amount.unwrap_or(0.)).abs() < 1e-12);
        }
        tx.rollback()?;
    }
    Ok(())
}
