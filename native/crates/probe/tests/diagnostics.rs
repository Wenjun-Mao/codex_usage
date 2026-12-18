use anyhow::Result;
use rusqlite::Connection;
use serde_json::{Value, json};
use usage_ledger::{open_reader, open_writer, revision};
use usage_probe::diagnostics;

const KEY: &str = "2026-12-11:accounting:6462b8628537acd616e08682c24b25830070cd05c0330f30a0e9a215f30de6df:allowance-index-2:report-13:cache-format-3";

fn data(db: &Connection) -> Result<Value> {
    let result = diagnostics(db)?;
    assert_eq!(result["schema_version"], 1);
    let text = result["text"].as_str().unwrap();
    assert!(!text.contains("PRIVATE"));
    assert!(text.len() <= 48 * 1024);
    Ok(serde_json::from_str(text)?)
}

fn seed(db: &Connection, key: &str, report: &Value) -> Result<()> {
    db.execute(
        "insert into allowance_report_cache values(?,?,1,?)",
        (revision(db)?, key, report.to_string()),
    )?;
    Ok(())
}

#[test]
fn incompatible_or_damaged_python_objects_are_not_evidence() -> Result<()> {
    let root = tempfile::tempdir()?;
    let db = open_writer(&root.path().join("ledger"))?;
    let fixture = json!({"captures":[],"report":{"windows":[{"estimate":{"value":4.5}}],
        "headline":0,"paces":[[{"name":"Recent"}]]}});
    seed(&db, KEY, &fixture)?;
    for (pointer, damage) in [
        ("/report", json!({})),
        ("/report/windows", json!("PRIVATE")),
        ("/report/windows/0/estimate", json!(false)),
        ("/report/headline", json!(3)),
        ("/report/paces/0", json!("PRIVATE")),
        ("/report/paces/0/0/name", json!("x".repeat(50000))),
        ("/captures", Value::Null),
    ] {
        let mut broken = fixture.clone();
        *broken.pointer_mut(pointer).unwrap() = damage;
        db.execute(
            "update allowance_report_cache set report_json=?",
            [broken.to_string()],
        )?;
        assert_eq!(
            data(&db)?["evidence"]["state"],
            "not_generated",
            "{pointer}"
        );
    }
    db.execute("update allowance_report_cache set report_json='{'", [])?;
    assert_eq!(data(&db)?["evidence"]["state"], "not_generated");
    Ok(())
}

#[test]
fn diagnostics_read_only_exact_revision_allowlist() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("ledger");
    let db = open_writer(&path)?;
    let cold = json!({"state":"not_generated","paces":[]});
    assert_eq!(data(&db)?["probe_code"], "not_captured");
    let fixture = json!({
        "captures":[{"timestamp":"PRIVATE"}],"report":{"headline":0,
        "windows":[{"estimate":{"value":4.5,"confidence":"High","path":"PRIVATE"}}],
        "paces":[[{"name":"Cycle","cost":3.25,"private":"PRIVATE",
            "reference":{"start":"2026","value":4.5,"other":"PRIVATE"}}],[{"name":"Recent"}]]}
    });
    for bad in [
        KEY.replace("report-13", "report-12"),
        KEY.replace("6462", "1111"),
        format!("{KEY}:pace-state"),
        KEY.replace("format-3", "format-2"),
    ] {
        seed(&db, &bad, &fixture)?;
    }
    assert_eq!(data(&db)?["evidence"], cold);
    seed(&db, KEY, &fixture)?;
    db.execute("insert into quota_reads(timestamp,plan,diagnostics) values('2026-10-10T00:00:00Z','pro','PRIVATE')",[])?;
    drop(db);
    let reader = open_reader(&path)?;
    let tx = reader.unchecked_transaction()?;
    let result = data(&tx)?;
    assert!(!tx.is_autocommit());
    assert_eq!(result["probe_code"], "other");
    let e = &result["evidence"];
    assert_eq!(e["state"], "cached");
    assert_eq!(e["headline_estimate"]["value"], 4.5);
    assert_eq!(e["window_count"], 1);
    assert_eq!(e["capture_count"], 1);
    assert_eq!(e["paces"][0]["reference"]["value"], 4.5);
    assert_eq!(e["paces"][1]["name"], "Recent");
    assert_eq!(e["omitted_paces"], 0);
    tx.commit()?;
    drop(reader);
    let db = open_writer(&path)?;
    db.execute("update allowance_report_cache set coverage_complete=0", [])?;
    assert_eq!(data(&db)?["evidence"], cold);
    db.execute(
        "update allowance_report_cache set coverage_complete=1,ledger_revision=ledger_revision+1",
        [],
    )?;
    assert_eq!(data(&db)?["evidence"], cold);
    Ok(())
}

#[test]
fn disclosure_counts_omitted_paces_and_limits_bytes() -> Result<()> {
    let root = tempfile::tempdir()?;
    let db = open_writer(&root.path().join("ledger"))?;
    let mut pace = json!({"name":"x".repeat(140)});
    for verbose in [false, true] {
        if verbose {
            for key in [
                "limit_id",
                "anchor",
                "reset",
                "reason",
                "method",
                "boundary",
                "calibrated_reason",
                "expires_at",
            ] {
                pace[key] = json!("\u{0001}".repeat(100));
            }
        }
        let report =
            json!({"captures":[],"report":{"paces":vec![vec![pace.clone();3];100],"windows":[]}});
        seed(&db, KEY, &report)?;
        let e = &data(&db)?["evidence"];
        let included = e["paces"].as_array().unwrap().len();
        assert_eq!(e["paces"][0]["name"].as_str().unwrap().len(), 96);
        assert_eq!(
            included + e["omitted_paces"].as_u64().unwrap() as usize,
            300
        );
        if verbose {
            assert!(included < 24);
        } else {
            assert_eq!(included, 24);
        }
        db.execute("delete from allowance_report_cache", [])?;
    }
    Ok(())
}
