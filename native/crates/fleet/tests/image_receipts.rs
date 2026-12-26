#![cfg(any(target_os = "macos", target_os = "linux"))]
#[allow(dead_code)]
mod common;
use anyhow::Result;
use common::*;
use serde_json::{Value, json};
use usage_fleet::export;

#[test]
fn absent_legacy_usage_keeps_the_operation_without_synthetic_token_counts() -> Result<()> {
    isolated(|dir| {
        let source = fixture(dir, "host")?;
        for value in ["", "null", " null ", "{}"] {
            let db = usage_ledger::open_writer(&source)?;
            db.execute("update ledger_image_events set usage_json=?", [value])?;
            drop(db);
            let data = export(&source, false)?;
            assert_eq!(data["tables"]["image"][0][20], "{}");
        }
        for value in ["0", "[]", "{\"total_tokens\":\"unknown\"}"] {
            let db = usage_ledger::open_writer(&source)?;
            db.execute("update ledger_image_events set usage_json=?", [value])?;
            drop(db);
            assert!(export(&source, false).is_err());
        }
        Ok(())
    })
}

#[test]
fn export_keeps_placement_counts_and_observed_zeros_but_not_private_receipt_ids() -> Result<()> {
    isolated(|dir| {
        let source = fixture(dir, "host")?;
        let db = usage_ledger::open_writer(&source)?;
        let usage = json!({"image_item_hash":"a".repeat(64),"reference_count":2,
            "text_input_tokens":0,"total_tokens":null,"image_output_tokens":null});
        db.execute("update ledger_image_events set usage_json=?", [usage])?;
        db.execute_batch("insert into ledger_image_events select 2,generation_id,'another','2026-11-06T14:00:00.000001+00:00',
            timestamp_us+1,task_id,root_task_id,usage_role,turn_id,project_id,kind,outcome,output_count,
            output_width,output_height,output_format,quality,model_family,model_variant,model_raw_identity,
            evidence_json,usage_json from ledger_image_events where image_event_id=1")?;
        drop(db);
        let data = export(&source, false)?;
        let ids = export(&source, true)?;
        let images = data["tables"]["image"].as_array().unwrap();
        assert_eq!(images.len(), 1);
        assert_eq!(ids["image"], json!([images[0][1]]));
        let fields: Value = serde_json::from_str(images[0][20].as_str().unwrap())?;
        assert_eq!(fields, json!({"reference_count":2,"text_input_tokens":0}));
        assert!(!data.to_string().contains("image_item_hash"));
        Ok(())
    })
}
