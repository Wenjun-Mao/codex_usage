use anyhow::{Context, Result};
use chrono::{DateTime, Duration, Utc};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use usage_account::{Engine, Snapshot, diagnostics::Projection};
use usage_ledger::{open_reader, open_writer, revision};
use usage_probe::diagnostics;

fn now() -> DateTime<Utc> {
    "2026-12-15T12:00:00Z".parse().unwrap()
}

fn data(db: &Connection) -> Result<Value> {
    let before = db.total_changes();
    let reply = diagnostics(db)?;
    assert_eq!(db.total_changes(), before);
    let text = reply["text"].as_str().unwrap();
    assert!(text.len() <= 48 * 1024);
    assert!(!text.contains("PRIVATE"));
    Ok(serde_json::from_str::<Value>(text)?["evidence"].take())
}

// Real priced usage and live observations. A repeated task sample must not
// count twice or cause a second copy of a window in diagnostics.
fn seed(db: &mut Connection) -> Result<()> {
    let tx = db.transaction()?;
    tx.execute_batch(
        r#"
        insert into ledger_sources values(1,'s','PRIVATE_PATH','PRIVATE_HOME','active',
            '0','0',100,0,'',null,0,0,'','');
        insert into ledger_generations values(1,1,'g',1,'trusted',100,0,'','',6,'',null);
        insert into ledger_projects values(1,'unit','PRIVATE_PROJECT','[]','git');
        insert into ledger_contexts values(1,'ctx',1,'','git','','','','[]');
        insert into ledger_models values(1,'gpt-6.2-sol');
        insert into ledger_tasks values('task','','root','PRIVATE_TASK',1,'','','');
    "#,
    )?;
    for i in 0_i64..6 {
        let at = now() - Duration::minutes(50 - i * 10);
        let stamp = at.to_rfc3339();
        tx.execute("insert into ledger_usage_events(generation_id,source_record_index,timestamp,timestamp_us,
            task_id,turn_id,model_id,context_id,parent_task_id,usage_role,input_tokens,cached_input_tokens,
            cache_write_input_tokens,output_tokens,reasoning_output_tokens,total_tokens)
            values(1,?,?,?,'task','turn',1,1,'','root',100000,0,0,0,0,100000)",
            params![i,stamp,at.timestamp_micros()])?;
        tx.execute(
            "insert into quota_reads(read_id,timestamp,plan,diagnostics) values(?,?,'pro','')",
            params![i + 1, stamp],
        )?;
        tx.execute("insert into quota_observations values(?1,?2,?2,1,'codex','primary','pro',?3,10080,?4,null,null)",
            params![format!("PRIVATE_ORIGIN_{i}"),stamp,10+i*5,now().timestamp()+86400])?;
        tx.execute(
            "insert into quota_provenance values(?,?,'live')",
            params![format!("PRIVATE_ORIGIN_{i}"), format!("read:{}", i + 1)],
        )?;
    }
    tx.execute_batch(
        "insert into quota_observations select 'copy',timestamp,last_timestamp,1,
        limit_id,slot,plan,used_percent,duration_minutes,resets_at,reset_credits,null
        from quota_observations where observation_key='PRIVATE_ORIGIN_1';
        insert into quota_provenance values('copy','PRIVATE_FILE','parsed');",
    )?;
    usage_ledger::advance(&tx)?;
    tx.commit()?;
    Ok(())
}

fn generate(db: &Connection, engine: &mut Engine, history: bool) -> Result<Option<Projection>> {
    let tx = db.unchecked_transaction()?;
    let id = usage_ledger::file_identity(&tx)?;
    let input = Snapshot {
        connection: &tx,
        file_id: &id,
        revision: revision(&tx)?,
        complete: usage_account::coverage(&tx)?["complete"] == true,
        now: now().timestamp(),
    };
    let support = engine.visit(input, |account| {
        if history {
            account.history(
                &json!({"kind":"","index":0,"capture_page":0,"capture_order":"newest",
                "uncertain_page":0}),
            )?;
        }
        Projection::prepare(account)
    })?;
    tx.commit()?;
    Ok(support)
}

fn publish(db: &mut Connection, projection: &Projection) -> Result<()> {
    let tx = db.transaction()?;
    projection.save(&tx)?;
    tx.commit()?;
    Ok(())
}

fn cold(db: &Connection) -> Result<()> {
    assert_eq!(data(db)?, json!({"state":"not_generated","paces":[]}));
    Ok(())
}

// Frozen Python _build_from_costs -> encode_report -> _cached_evidence on
// the six readings above at $0.20 per usage event, including the duplicate.
fn reference() -> Value {
    let paces = [
        ("Recent", Some(3600)),
        ("Daily", Some(86400)),
        ("Cycle", None),
    ]
    .map(|(name, horizon)| {
        json!({
            "name":name, "limit_id":"codex", "duration_minutes":10080,
            "anchor":1797336000.0, "reset":1797422400, "method":"calibrated cost",
            "reason":"", "boundary":"left censored", "span_seconds":3000.0,
            "horizon_seconds":horizon, "observations":6, "movement":25.0,
            "rate":30.0, "gap_seconds":600.0, "corrections":0, "conflicts":0,
            "cost":1.0, "observed_start":"2026-12-15T11:10:00+00:00",
            "coverage_complete":true, "unpriced_tokens":0, "calibrated_reason":"",
            "exhaustion":1797343800.0, "reset_balance":-655.0, "expires_at":null,
            "reference":{"value":4.0, "previous":false, "start":"2026-12-15T11:10:00+00:00",
                "end":"2026-12-15T12:00:00+00:00", "available_at":"2026-12-15T12:00:00+00:00",
                "confidence":"Low/provisional"}
        })
    });
    json!({"state":"cached","window_count":1,"capture_count":6,"paces":paces,"omitted_paces":0,
        "headline_estimate":{"confidence":"Low/provisional","value":4.0,"span":25,"bins":6,
            "cost_span":1.0,"r_squared":1.0,"sensitivity_ratio":1.0000000000000004}})
}

#[test]
fn generation_cold_warm_restart_and_invalidation() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("ledger");
    let mut db = open_writer(&path)?;
    let mut engine = Engine::default();
    assert!(generate(&db, &mut engine, true)?.is_none());
    seed(&mut db)?;
    let rev = revision(&db)?;
    cold(&db)?;
    assert!(generate(&db, &mut engine, false)?.is_none());
    cold(&db)?;
    let projection = generate(&db, &mut engine, true)?.context("no history support")?;
    cold(&db)?;
    assert!(projection.save(&db).is_err());
    let tx = db.transaction()?;
    projection.save(&tx)?;
    tx.rollback()?;
    cold(&db)?;
    publish(&mut db, &projection)?;
    let e = data(&db)?;
    assert_eq!(e, reference());
    let before = db.total_changes();
    let warm = generate(&db, &mut engine, true)?.unwrap();
    publish(&mut db, &warm)?;
    assert_eq!(db.total_changes(), before);
    assert_eq!(revision(&db)?, rev);
    drop(db);
    let reader = open_reader(&path)?;
    let tx = reader.unchecked_transaction()?;
    assert_eq!(data(&tx)?, e);
    let mut db = open_writer(&path)?;
    let write = db.transaction()?;
    usage_ledger::advance(&write)?;
    write.commit()?;
    assert_eq!(data(&tx)?, e);
    tx.commit()?;
    cold(&reader)?;
    assert!(publish(&mut db, &projection).is_err());
    let again = generate(&reader, &mut Engine::default(), true)?.unwrap();
    publish(&mut db, &again)?;
    assert_eq!(data(&reader)?, e);
    assert_eq!(
        db.query_row("select count(*) from allowance_report_cache", [], |r| r
            .get::<_, i64>(0))?,
        1
    );
    Ok(())
}

#[test]
fn reject_retagging_damage_and_same_revision_changes() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut db = open_writer(&root.path().join("ledger"))?;
    seed(&mut db)?;
    let projection = generate(&db, &mut Engine::default(), true)?.unwrap();
    publish(&mut db, &projection)?;
    let stored: String =
        db.query_row("select report_json from allowance_report_cache", [], |r| {
            r.get(0)
        })?;
    assert!(stored.len() <= 48 * 1024 && !stored.contains("PRIVATE"));
    assert!(!stored.contains("\"windows\"") && !stored.contains("\"captures\""));
    for change in [
        "update allowance_report_cache set pricing_revision=pricing_revision||'other'",
        "update allowance_report_cache set ledger_revision=ledger_revision+1",
        "update allowance_report_cache set coverage_complete=0",
        "update allowance_report_cache set report_json='{'",
        "update allowance_report_cache set report_json=printf('%050000d',1)",
        "update allowance_report_cache set report_json=json_set(report_json,'$.version',999)",
        "update allowance_report_cache set report_json=json_set(report_json,'$.evidence.capture_count',800)",
        "update allowance_report_cache set report_json=json_set(report_json,'$.evidence.paces[0].name','PRIVATE')",
        "update dashboard_preparation_state set epoch='replacement'",
        "update dashboard_preparation_state set generation='damaged'",
        "delete from dashboard_preparation_state",
        "insert into dashboard_preparation_state select * from dashboard_preparation_state",
        "update quota_observations set used_percent=27 where observation_key='PRIVATE_ORIGIN_2'",
        "drop trigger dashboard_preparation_quota_reads_update",
    ] {
        let tx = db.transaction()?;
        tx.execute_batch(change)?;
        cold(&tx)?;
        if !change.starts_with("update allowance_report_cache") {
            assert!(projection.save(&tx).is_err(), "{change}");
        }
        tx.rollback()?;
    }
    // This changes coverage without advancing the independent generation.
    let tx = db.transaction()?;
    tx.execute_batch(
        "insert into parser_checkpoints values
        ('s',100,1,0,'0','0','','','task','{\"history_gap_ordinal\":1}')",
    )?;
    assert_eq!(usage_account::coverage(&tx)?["complete"], false);
    cold(&tx)?;
    assert!(projection.save(&tx).is_err());
    tx.commit()?;
    let partial = generate(&db, &mut Engine::default(), true)?.unwrap();
    publish(&mut db, &partial)?;
    let p = data(&db)?;
    assert_eq!(p["state"], "cached");
    assert_eq!(p["paces"][0]["coverage_complete"], false);
    assert_eq!(
        p["paces"][0]["calibrated_reason"],
        "incomplete local coverage"
    );
    Ok(())
}

#[test]
fn surviving_python_row_cannot_restore_an_expired_publication() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut db = open_writer(&root.path().join("ledger"))?;
    seed(&mut db)?;
    let legacy = "2026-12-11:accounting:6462b8628537acd616e08682c24b25830070cd05c0330f30a0e9a215f30de6df:allowance-index-2:report-13:cache-format-3";
    let old = json!({"report":{"windows":[],"paces":[[{"name":"Older"}]]},"captures":[]});
    db.execute(
        "insert into allowance_report_cache values(?,?,1,?)",
        params![revision(&db)?, legacy, old.to_string()],
    )?;
    assert_eq!(data(&db)?["paces"][0]["name"], "Older");
    let p = generate(&db, &mut Engine::default(), true)?.unwrap();
    publish(&mut db, &p)?;
    assert_eq!(data(&db)?["paces"][0]["name"], "Recent");
    db.execute(
        "update ledger_usage_events set input_tokens=input_tokens+1",
        [],
    )?;
    cold(&db)?;
    assert!(publish(&mut db, &p).is_err());
    let legacy_payload: String = db.query_row(
        "select report_json from allowance_report_cache
        where pricing_revision=?",
        [legacy],
        |r| r.get(0),
    )?;
    assert_eq!(legacy_payload, old.to_string());
    Ok(())
}

#[test]
fn many_native_series_are_bounded_in_storage_and_export() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut db = open_writer(&root.path().join("ledger"))?;
    seed(&mut db)?;
    let tx = db.transaction()?;
    for i in 0..32 {
        let key = format!("extra-{i:02}");
        tx.execute("insert into quota_observations
            select ?1,timestamp,last_timestamp,1,?1,slot,plan,used_percent,duration_minutes,
            resets_at,reset_credits,null from quota_observations where observation_key='PRIVATE_ORIGIN_5'",
            [&key])?;
        tx.execute(
            "insert into quota_provenance values(?,'read:6','live')",
            [&key],
        )?;
    }
    tx.commit()?;
    let p = generate(&db, &mut Engine::default(), true)?.unwrap();
    publish(&mut db, &p)?;
    let size: i64 = db.query_row(
        "select octet_length(report_json) from allowance_report_cache",
        [],
        |r| r.get(0),
    )?;
    assert!(size <= 48 * 1024);
    let e = data(&db)?;
    assert_eq!(e["capture_count"], 38);
    assert_eq!(e["window_count"], 33);
    assert_eq!(e["paces"].as_array().unwrap().len(), 24);
    assert_eq!(e["omitted_paces"], 75);
    Ok(())
}
