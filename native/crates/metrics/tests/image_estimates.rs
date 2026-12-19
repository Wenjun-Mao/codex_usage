#[allow(dead_code)]
mod common;

use anyhow::Result;
use common::{database, filter};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use usage_metrics::images;

fn report(db: &Connection) -> Result<(String, Value)> {
    images(db, &filter()?, &json!({"complete":true}))
}

fn reset(db: &Connection) -> Result<()> {
    db.execute(
        "DELETE FROM ledger_image_events WHERE image_event_id<>1",
        [],
    )?;
    db.execute(
        "UPDATE ledger_image_events SET outcome='succeeded',output_count=1,
         output_width=null,output_height=null,quality='',evidence_json='[]',usage_json='{}'",
        [],
    )?;
    Ok(())
}

#[test]
fn blended_average_is_separate_and_only_for_unmetered_successes() -> Result<()> {
    let (db, _root) = database()?;
    reset(&db)?;
    let (html, v) = report(&db)?;
    let s = &v["summary"];
    assert_eq!(
        s["estimate"],
        json!({
            "outputs":1,"blended_outputs":1,"reference_count":0,
            "image_output_tokens":1224,"image_input_tokens":3050,"text_input_tokens":319,
            "api_usd":0.062715,"credits":1.567875
        })
    );
    assert_eq!(s["api_usd"]["estimated_operation_count"], 1);
    assert_eq!(s["api_usd"]["exact_amount"], 0.0);
    assert_eq!(s["credits"]["estimated_operation_count"], 1);
    assert_eq!(s["credits"]["unpriced_operation_count"], 0);
    assert_eq!(v["models"][0]["label"], "Unresolved image model");
    assert!(html.contains("est. $0.0627") && html.contains("est. 1.57 credits"));
    assert!(html.contains("not measured usage or account debits"));
    for (outcome, count) in [("failed", 1), ("attempted", 1), ("succeeded", 0)] {
        db.execute(
            "UPDATE ledger_image_events SET outcome=?,output_count=?",
            params![outcome, count],
        )?;
        let (_, p) = report(&db)?;
        assert_eq!(p["summary"]["output_count"], 0);
        assert!(p["summary"].get("estimate").is_none());
        assert_eq!(p["summary"]["api_usd"]["unpriced_operation_count"], 1);
    }
    Ok(())
}

#[test]
fn batch_has_portraits_landscapes_and_two_recorded_references() -> Result<()> {
    let (db, _root) = database()?;
    reset(&db)?;
    db.execute("DELETE FROM ledger_image_events", [])?;
    for i in 1..=40 {
        let (w, h) = if i <= 34 { (1122, 1402) } else { (1448, 1086) };
        db.execute(
            "INSERT INTO ledger_image_events VALUES (?1,1,'op'||?1,'',1793512800000000,
             't','t','root','turn',1,'generate','succeeded',1,?2,?3,'png','auto','','','','[]',?4)",
            params![
                i,
                w,
                h,
                json!({"reference_count":u32::from(i<=2),"image_output_tokens":null})
            ],
        )?;
    }
    let (html, v) = report(&db)?;
    let s = &v["summary"];
    assert_eq!(s["estimate"], v["projects"][0]["summary"]["estimate"]);
    assert_eq!(s["estimate"], v["models"][0]["summary"]["estimate"]);
    assert_eq!(
        s["estimate"],
        json!({
            "outputs":40,"blended_outputs":0,"reference_count":2,
            "image_output_tokens":64734,"image_input_tokens":2848,"text_input_tokens":12760,
            "api_usd":2.028604,"credits":50.7151
        })
    );
    assert_eq!(s["api_usd"]["estimated_operation_count"], 40);
    assert!(html.contains("64,734") && !html.contains("40 unpriced"));
    Ok(())
}

#[test]
fn mixed_batches_preserve_measured_totals_and_charge_placements_once() -> Result<()> {
    let (db, _root) = database()?;
    let (_, before) = report(&db)?;
    let metadata = json!({"image_item_hash":"a".repeat(64),"reference_count":2});
    for (id, time) in [(10, 1793512800000000i64), (11, 1793599200000000)] {
        db.execute(
            "INSERT INTO ledger_image_events VALUES (?1,1,'batch'||?1,'',?2,
             't','t','root','turn',1,'edit_reference','succeeded',3,null,null,'png','auto','','','','[]',?3)",
            params![id,time,metadata]
        )?;
    }
    let (html, after) = report(&db)?;
    let s = &after["summary"];
    assert_eq!(s["output_count"], 5);
    assert_eq!(s["estimate"]["outputs"], 3);
    assert_eq!(s["estimate"]["image_input_tokens"], 2848);
    assert_eq!(s["estimate"]["api_usd"], 0.137729);
    for field in ["api_usd", "credits"] {
        for key in [
            "exact_amount",
            "exact_operation_count",
            "unpriced_operation_count",
        ] {
            assert_eq!(s[field][key], before["summary"][field][key]);
        }
    }
    assert!(html.contains("est. $0.1377; 1 unpriced"));
    let next = usage_metrics::Filter {
        start_us: Some(1793599200000000),
        end_us: None,
        ..filter()?
    };
    let (_, duplicate_day) = images(&db, &next, &Value::Null)?;
    assert_eq!(duplicate_day["summary"]["output_count"], 0);
    Ok(())
}

#[test]
fn no_guess_over_unsupported_models_partial_usage_or_unsupported_quality() -> Result<()> {
    let (db, _root) = database()?;
    reset(&db)?;
    let e =
        |name: &str| json!({"source":"response_usage","confidence":"exact","raw_identity":name});
    for (evidence, usage, quality) in [
        (json!([e("gpt-image-2.5")]), json!({}), ""),
        (json!([e("gpt-image-2"), e("gpt-image-2.9")]), json!({}), ""),
        (json!([e("gpt-image-2"), e("gpt-image-2.5")]), json!({}), ""),
        (json!([]), json!({"image_output_tokens":0}), "auto"),
        (json!([]), json!({"reference_count":-1}), ""),
        (json!([]), json!({}), "ultra"),
        (json!([]), json!({}), "high"),
    ] {
        db.execute(
            "UPDATE ledger_image_events SET evidence_json=?,usage_json=?,quality=?",
            params![evidence, usage, quality],
        )?;
        assert!(report(&db)?.1["summary"].get("estimate").is_none());
    }
    db.execute(
        "UPDATE ledger_image_events SET output_width=1536,output_height=1024,usage_json=?",
        [json!({"reference_count":0})],
    )?;
    let (_, p) = report(&db)?;
    assert_eq!(p["summary"]["estimate"]["image_output_tokens"], 5488);
    assert_eq!(p["summary"]["estimate"]["image_input_tokens"], 0);
    db.execute(
        "UPDATE ledger_image_events SET timestamp_us=1789171199999999",
        [],
    )?;
    assert!(report(&db)?.1["summary"].get("estimate").is_none());
    Ok(())
}
