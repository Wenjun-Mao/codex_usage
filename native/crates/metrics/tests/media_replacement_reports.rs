//! Verify the query and report through their public interfaces. In particular,
//! a valid local hour must be present in both aggregation and the calendar.
use anyhow::Result;
use chrono::{DateTime, Duration, Utc};
use rusqlite::Connection;
use serde_json::{Value, json};
use usage_metrics::{Filter, SpeedSnapshot, images, speed_report_at};
use usage_query::{Query, Selection, midnight, parse_date};

fn evidence(name: &str, source: &str, confidence: &str) -> Value {
    json!({"source":source,"confidence":confidence,"raw_identity":name})
}

fn check_model(items: Value, label: &str, priced: bool) -> Result<()> {
    let (_dir, db) = ledger()?;
    db.execute(
        "DELETE FROM ledger_image_events WHERE image_event_id!=1",
        [],
    )?;
    let usage = json!({"text_input_tokens":0,"cached_text_input_tokens":0,"image_input_tokens":0,
        "cached_image_input_tokens":0,"text_output_tokens":0,"image_output_tokens":1});
    db.execute(
        "UPDATE ledger_image_events SET output_count=1,evidence_json=?,usage_json=?",
        (&items, usage),
    )?;
    check_report(&db, items, label, priced)
}

fn check_report(db: &Connection, items: Value, label: &str, priced: bool) -> Result<()> {
    let (_, p) = images(
        db,
        &filter("UTC", "2026-11-01", "today")?,
        &json!({"complete":true}),
    )?;
    assert_eq!(p["summary"]["operation_count"], 1);
    assert_eq!(p["models"][0]["label"], label);
    for money in ["api_usd", "credits"] {
        assert_eq!(
            p["summary"][money]["unpriced_operation_count"],
            u8::from(!priced)
        );
    }
    assert_eq!(
        p["summary"]["api_usd"]["exact_operation_count"],
        u8::from(priced)
    );
    assert_eq!(
        db.query_row("SELECT evidence_json FROM ledger_image_events", [], |r| {
            r.get::<_, Value>(0)
        })?,
        items
    );
    Ok(())
}

#[test]
fn future_image_identity_is_visible_but_not_priced() -> Result<()> {
    let name = "gpt-image-2.6-orbit";
    let mut future = evidence(name, "response_usage", "exact");
    check_model(json!([future]), "Unresolved image model", false)?;

    // Native admission uses the event type, not a name-only recognizer.
    // Publish the raw future identity before querying the very same ledger.
    let (dir, mut db) = ledger()?;
    let state = json!({"metadata":{"session_id":"t","cwd":"a"},
        "root_session_id":"t","current_turn_id":"turn","image_capture":[]});
    let row = json!({"type":"response_item","timestamp":"2026-11-01T06:00:00Z",
        "payload":{"type":"image_generation","id":"future","model":name,"data":[{}],
            "usage":{"text_input_tokens":0,"cached_text_input_tokens":0,"image_input_tokens":0,
                "cached_image_input_tokens":0,"text_output_tokens":0,"image_output_tokens":1}}});
    let mut batch = usage_signals::ImageBatch::default();
    batch.observe(dir.path(), &row, &serde_json::to_vec(&row)?, &state)?;
    assert!(batch.pending()?.is_empty());
    let tx = db.transaction()?;
    tx.execute("DELETE FROM ledger_image_events", [])?;
    tx.execute(
        "INSERT INTO parser_checkpoints
         SELECT source_key,captured_size,record_count,0,source_device,source_inode,
            head_sha256,boundary_sha256,'t',?
         FROM ledger_sources JOIN ledger_generations USING(source_id) WHERE generation_id=1",
        [&state],
    )?;
    batch.publish(&tx, "s", 1, None)?;
    tx.commit()?;
    let admitted: Value = db.query_row(
        "SELECT json_group_array(json_array(tool_call_id,kind,outcome,output_count,
            model_family,model_variant,model_raw_identity)) FROM ledger_image_events",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(
        admitted,
        json!([[
            "future",
            "generate",
            "succeeded",
            1,
            "unknown",
            "unknown",
            name
        ]])
    );
    future["version"] = json!("");
    check_report(&db, json!([future]), "Unresolved image model", false)
}

#[test]
fn conflicting_tool_identity_blocks_both_prices_without_hiding_response_model() -> Result<()> {
    let response = evidence("gpt-image-2", "response_usage", "exact");
    let tool = evidence("gpt-image-2.5-sunburst", "tool_invocation", "high");
    check_model(json!([response]), "GPT Image 2", true)?;
    check_model(json!([response, tool]), "GPT Image 2", false)
}

#[test]
fn named_response_wins_over_signed_family_but_only_compatible_evidence_prices() -> Result<()> {
    let mut signed = evidence("gpt-image", "signed_c2pa", "high");
    signed["version"] = json!("2.0");
    let tool = evidence("gpt-image-2.5-sunburst", "tool_invocation", "high");
    let response = evidence("gpt-image-2.5-flare", "response_usage", "exact");
    check_model(
        json!([signed, tool, response]),
        "GPT Image 2.5 Flare",
        false,
    )?;
    signed["version"] = json!("2.5");
    let named = evidence("gpt-image-2.5-sunburst", "response_usage", "exact");
    check_model(json!([signed, named]), "GPT Image 2.5 Sunburst", true)
}

#[test]
fn exact_confidence_wins_in_either_tool_order() -> Result<()> {
    let low = evidence("gpt-image-2", "tool_invocation", "low");
    let high = evidence("gpt-image-2.5-sunburst", "tool_invocation", "high");
    let exact = evidence("gpt-image-2.5-flare", "tool_invocation", "exact");
    for items in [json!([exact, high, low]), json!([low, exact, high])] {
        check_model(items, "GPT Image 2.5 Flare", false)?;
    }
    Ok(())
}

fn filter(zone: &str, day: &str, range: &str) -> Result<Filter<'static>> {
    let query = Query::from([("range".into(), vec![range.into()])]);
    let timezone = zone.parse()?;
    let now = midnight(timezone, parse_date(day)?)? + Duration::hours(12);
    let s = Selection::parse(&query, &json!({"timezone":zone}), now)?;
    Ok(Filter {
        start_us: s.start_us,
        end_us: s.end_us,
        timezone,
        projects: &[],
        transitions: true,
        theme: "day",
        scope: "media report",
    })
}

// Bind the directory first so SQLite closes before Windows removes its files.
fn ledger() -> Result<(tempfile::TempDir, Connection)> {
    let dir = tempfile::tempdir()?;
    let db = usage_ledger::open_writer(&dir.path().join("ledger/test.db"))?;
    db.execute_batch(include_str!("fixture.sql"))?;
    Ok((dir, db))
}

fn hourly() -> Query {
    Query::from([("speed_granularity".into(), vec!["hourly".into()])])
}

#[test]
fn reasoning_counts_once_for_speed_eligibility_and_hourly_rate() -> Result<()> {
    let day = "2026-10-08";
    let f = filter("UTC", day, "today")?;
    // Exercise both the parser example and the observed fixture's write count.
    for writes in [3, 5] {
        let (_dir, db) = ledger()?;
        db.execute(
            "WITH samples(i,n) AS (VALUES (1,600),(2,600),(3,600),(4,600),(5,600),(6,499))
             INSERT INTO ledger_usage_events
             SELECT i,1,i,printf('2026-10-08T12:00:%02d.001000+00:00',i*2),
                1791460800001000+i*2000000,'t','turn-'||i,1,1,'','root',100,20,?,n,200,n+100
             FROM samples",
            [writes],
        )?;
        db.execute_batch(
            "INSERT INTO ledger_speed_facts
             SELECT generation_id,source_record_index,'reasoning-'||event_id,timestamp_us,
                json_object('usage',json_array(input_tokens,cached_input_tokens,cache_write_input_tokens,
                    output_tokens,reasoning_output_tokens,total_tokens),
                    'min_item_ms',1000,'metric_version',1,'start_ms',timestamp_us/1000-2001,
                    'end_ms',timestamp_us/1000-1),'sig',''
             FROM ledger_usage_events WHERE event_id BETWEEN 1 AND 6;
             INSERT INTO ledger_speed_identities
             SELECT response_id,generation_id,record_index,0 FROM ledger_speed_facts
             WHERE response_id LIKE 'reasoning-%';",
        )?;
        let snapshot = SpeedSnapshot::read(&db, &f, &hourly(), parse_date(day)?)?;
        let report = snapshot.report()?;
        assert!(report.summary("gpt-6.2-sol").contains(">300.0</span>"));
        assert!(report.html.contains("Exclusions: short response: 1."));
        assert_eq!(report.html.matches(r#"<tr id="speed-detail-"#).count(), 1);
        assert!(report.html.contains(concat!(
            "<td>2026-10-08T12:00:00+00:00</td><td>300.0</td><td>300.0-300.0</td>",
            "<td>5</td><td>1</td><td>1</td>"
        )));
    }
    Ok(())
}

#[test]
fn hourly_pages_keep_global_bounds_and_reject_outside_dates() -> Result<()> {
    let (_dir, db) = ledger()?;
    let day = "2026-10-08";
    let f = filter("UTC", day, "30d")?;
    let snapshot = SpeedSnapshot::read(&db, &f, &hourly(), parse_date(day)?)?;
    let latest = snapshot.report()?.navigation;
    assert_eq!(latest["window_start"], "2026-10-02");
    assert_eq!(latest["window_end"], day);
    assert_eq!(latest["previous"], "2026-09-25");
    let mut q = hourly();
    q.insert(
        "speed_window_start".into(),
        vec![latest["previous"].as_str().unwrap().into()],
    );
    let earlier = snapshot.navigate(&q)?.navigation;
    assert_eq!(earlier["next"], latest["window_start"]);
    for page in [&latest, &earlier] {
        assert_eq!(page["min_date"], "2026-09-09");
        assert_eq!(page["max_date"], day);
    }
    assert_eq!(
        earlier["scope"].as_str().unwrap(),
        latest["scope"].as_str().unwrap()
    );
    q.insert("speed_window_start".into(), vec!["1900-01-01".into()]);
    assert!(snapshot.navigate(&q).is_err());
    Ok(())
}

#[test]
fn saved_today_requires_prior_scope_to_advance_across_midnight() -> Result<()> {
    let (_dir, db) = ledger()?;
    let today = |day: &str, q: &Query| -> Result<Value> {
        Ok(speed_report_at(&db, &filter("UTC", day, "today")?, q, parse_date(day)?)?.navigation)
    };
    let mut q = hourly();
    q.insert("range".into(), vec!["today".into()]);
    let old = today("2026-10-08", &q)?;
    assert_eq!(old["window_start"], "2026-10-08");
    let next = "2026-10-09";
    let current = today(next, &q)?;
    q.insert(
        "speed_window_start".into(),
        vec![old["window_start"].as_str().unwrap().into()],
    );
    assert!(today(next, &q).is_err());
    for bad in ["invalid", current["scope"].as_str().unwrap()] {
        q.insert("speed_window_scope".into(), vec![bad.into()]);
        assert!(today(next, &q).is_err());
    }
    q.insert(
        "speed_window_scope".into(),
        vec![old["scope"].as_str().unwrap().into()],
    );
    let advanced = today(next, &q)?;
    assert_eq!(advanced["window_start"], next);
    assert_eq!(advanced["window_end"], next);
    assert_ne!(advanced["scope"], old["scope"]);
    Ok(())
}

// Five independent responses per instant make every input bucket visible.
fn buckets(zone: &str, day: &str, times: &[DateTime<Utc>]) -> Result<Vec<String>> {
    let (_dir, mut db) = ledger()?;
    let tx = db.transaction()?;
    tx.execute_batch(
        "DELETE FROM ledger_speed_identities; DELETE FROM ledger_speed_facts;
        DELETE FROM ledger_usage_events;",
    )?;
    for (i, t) in times.iter().enumerate() {
        tx.execute("WITH seq(n) AS (VALUES (1),(2),(3),(4),(5))
            INSERT INTO ledger_usage_events SELECT ?1+n,1,?1+n,?2,?3,'t','turn',1,1,'','root',0,0,0,600,100,600
            FROM seq", (i as i64*5,t.to_rfc3339(),t.timestamp_micros()))?;
    }
    tx.execute_batch(
        "INSERT INTO ledger_speed_facts
        SELECT generation_id,source_record_index,'response'||event_id,timestamp_us,
        json_object('usage',json_array(0,0,0,600,100,600),'min_item_ms',1000,'metric_version',1,
        'start_ms',0,'end_ms',2000),'sig','' FROM ledger_usage_events;
        INSERT INTO ledger_speed_identities
        SELECT response_id,generation_id,record_index,0 FROM ledger_speed_facts;",
    )?;
    let f = filter(zone, day, "today")?;
    let report = speed_report_at(&tx, &f, &hourly(), parse_date(day)?)?;
    let mut labels = vec![];
    for row in report.html.split(r#"<tr id="speed-detail-"#).skip(1) {
        let row = row.split_once("</tr>").unwrap().0;
        assert!(row.ends_with("<td>5</td><td>1</td><td>1</td>"));
        labels.push(
            row.split_once("<td>")
                .unwrap()
                .1
                .split_once("</td>")
                .unwrap()
                .0
                .to_owned(),
        );
    }
    Ok(labels)
}

#[test]
fn toronto_gap_and_fold_have_23_and_25_distinct_hourly_buckets() -> Result<()> {
    let zone = "America/Toronto";
    for (day, n) in [("2026-03-08", 23), ("2026-11-01", 25)] {
        let start = midnight(zone.parse()?, parse_date(day)?)?;
        let times: Vec<_> = (0..n).map(|h| start + Duration::hours(h)).collect();
        let labels = buckets(zone, day, &times)?;
        assert_eq!(labels.len(), n as usize);
        assert_eq!(
            labels
                .iter()
                .collect::<std::collections::HashSet<_>>()
                .len(),
            labels.len()
        );
        if n == 25 {
            assert_eq!(
                &labels[1..3],
                ["2026-11-01T01:00:00-04:00", "2026-11-01T01:00:00-05:00"]
            );
        } else {
            assert!(!labels.iter().any(|label| label.contains("T02:")));
        }
    }
    Ok(())
}

#[test]
fn partial_hour_changes_keep_real_five_sample_aggregate_keys() -> Result<()> {
    for (zone, instant, label) in [
        (
            "Australia/Lord_Howe",
            "2026-10-04T03:00:00+11:00",
            "2026-10-04T03:00:00+11:00",
        ),
        (
            "Australia/Lord_Howe",
            "2026-04-05T02:00:00+10:30",
            "2026-04-05T02:00:00+10:30",
        ),
        (
            "Pacific/Chatham",
            "2026-09-27T03:50:00+13:45",
            "2026-09-27T03:00:00+13:45",
        ),
    ] {
        assert_eq!(buckets(zone, &instant[..10], &[instant.parse()?])?, [label]);
    }
    Ok(())
}

#[test]
fn chatham_alias_labels_share_nominal_time_but_not_calendar_position() -> Result<()> {
    let before = "2026-09-27T02:00:00+12:45";
    let after = "2026-09-27T03:00:00+13:45";
    assert_eq!(
        before.parse::<DateTime<Utc>>()?,
        after.parse::<DateTime<Utc>>()?
    );
    let times = [
        "2026-09-27T03:50:00+13:45".parse()?,
        "2026-09-27T02:40:00+12:45".parse()?,
    ];
    assert_eq!(
        buckets("Pacific/Chatham", "2026-09-27", &times)?,
        [before, after]
    );
    Ok(())
}
