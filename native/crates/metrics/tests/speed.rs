mod common;
use anyhow::Result;
use common::*;
use percent_encoding::percent_decode_str;
use serde_json::{Value, json};
use usage_metrics::{SpeedSnapshot, speed, speed_report, speed_report_at, speed_status};
use usage_query::{Query, parse_date};

#[test]
fn paging_a_fixed_snapshot_needs_no_database_and_fresh_reads_see_new_facts() -> Result<()> {
    let (db, _root) = database()?;
    let f = filter()?;
    let state = SpeedSnapshot::read(&db, &f, &Query::new(), parse_date("2026-11-03")?)?;
    let q = serde_json::from_value(
        json!({"speed_granularity":["hourly"],"speed_window_start":["2026-10-27"]}),
    )?;
    let expected = speed_report(&db, &f, &q)?;
    db.execute_batch(
        "UPDATE ledger_speed_facts SET reason='missing_tool_interval';
        UPDATE ledger_meta SET value='10' WHERE key='speed_revision'",
    )?;
    assert!(speed_report(&db, &f, &q)?.summaries.is_empty());
    drop(db);
    let page = state.navigate(&q)?;
    assert_eq!(page.navigation, expected.navigation);
    assert_eq!(page.html, expected.html);
    assert_eq!(page.summaries, state.report()?.summaries);
    Ok(())
}

#[test]
fn today_bounds_include_open_exclude_close_and_require_five_samples() -> Result<()> {
    let (db, _root) = database()?;
    let mut f = filter()?;
    let open = "2026-11-01T06:30:00Z"
        .parse::<chrono::DateTime<chrono::Utc>>()?
        .timestamp_micros();
    f.start_us = Some(open);
    f.end_us = Some(open + 1);
    let q = serde_json::from_value(json!({"range":["today"]}))?;
    let r = speed_report(&db, &f, &q)?;
    assert_eq!(r.navigation["granularity"], "hourly");
    assert!(r.summary("gpt-6.2-sol").contains("5 responses"));
    db.execute(
        "UPDATE ledger_speed_facts SET timestamp_us=timestamp_us+1 WHERE record_index=301",
        [],
    )?;
    let r = speed_report(&db, &f, &q)?;
    assert!(r.summary("gpt-6.2-sol").contains("Unavailable"));
    assert!(!r.html.contains("speed-detail-"));
    assert!(
        r.html
            .contains("Account-wide timing history: 2 sources checked")
    );
    Ok(())
}

#[test]
fn full_dashboard_sections_match_reference_and_consume_read_only_snapshot() -> Result<()> {
    let (db, _root) = database()?;
    db.execute_batch("PRAGMA query_only=ON; BEGIN")?;
    let f = filter()?;
    assert_eq!(
        speed_status(&db)?,
        json!({"revision":9,"metric_version":1,"complete":1,"pending":1,
        "unmeasurable":1,"reasons":{"missing_source":1}})
    );
    for (mode, digest) in [
        (
            "daily",
            "90357df7d2ed7fc041f707177bcdea2c8d0e45cd21e6d86fcd21fc9f307c8840",
        ),
        (
            "hourly",
            "037b22fc0538105e92a18c0e3a6308e7c0316e27e8c0a7a8b5343cb156ceba9c",
        ),
    ] {
        let q = serde_json::from_value(json!({"range":["30d"],"speed_granularity":[mode]}))?;
        let report = speed_report(&db, &f, &q)?;
        assert_eq!(
            report.navigation,
            json!({"scope":f.scope,"granularity":mode,"min_date":"2026-10-05",
            "max_date":"2026-11-03","window_start":"2026-10-28","window_end":"2026-11-03",
            "previous":"2026-10-21","next":null})
        );
        assert_eq!(
            report.summary("gpt-6.2-sol"),
            r#"<span title="Median speed: 297.8 tokens/s&#10;Typical range (middle 50%): 161.4-539.3 tokens/s&#10;42 responses across 1 task">297.8</span>"#
        );
        assert!(report.summary("Test <script>").contains("Small sample"));
        assert!(report.summary("missing").contains("Unavailable"));
        assert!(!report.html.contains("<script>"));
        if mode == "hourly" {
            assert!(report.html.contains("2026-11-01T01:00:00-04:00"));
            assert!(report.html.contains("2026-11-01T01:00:00-05:00"));
            assert!(!report.html.contains("<td>2026-11-01T03:00:00-05:00"));
        }
        assert_eq!(
            sha(&report.html),
            digest,
            "{mode}: {} bytes",
            report.html.len()
        );
    }
    Ok(())
}

#[test]
fn hourly_paging_commands_round_trip_with_exact_host_contract() -> Result<()> {
    let (db, _root) = database()?;
    let f = filter()?;
    let q = serde_json::from_value(
        json!({"speed_granularity":["hourly"],"speed_window_start":["2026-10-12"]}),
    )?;
    let (html, nav) = speed(&db, &f, &q)?;
    assert!(html.contains("No measurable speed in this window."));
    assert!(html.contains("speed-selection") && html.contains("overview-0"));
    assert_eq!(nav["previous"], "2026-10-05");
    assert_eq!(nav["next"], "2026-10-19");
    let mut seen = vec![];
    for part in html.split("command:codexUsage.navigateSpeed?").skip(1) {
        let payload = percent_decode_str(part.split('"').next().unwrap()).decode_utf8()?;
        let args: Value = serde_json::from_str(&payload)?;
        let a = &args[0];
        let date = a["windowStart"].as_str().unwrap();
        let mode = a["granularity"].as_str().unwrap();
        assert_eq!(
            args,
            json!([{"scope":f.scope,"granularity":mode,"windowStart":date}])
        );
        let q = serde_json::from_value(
            json!({"speed_granularity":[mode],"speed_window_start":[date],"speed_window_scope":[f.scope]}),
        )?;
        let (_, new) = speed(&db, &f, &q)?;
        assert_eq!(new["window_start"], date);
        assert_eq!(new["granularity"], mode);
        seen.push(format!("{mode}:{date}"));
    }
    assert_eq!(
        seen,
        [
            "daily:2026-10-12",
            "hourly:2026-10-12",
            "hourly:2026-10-05",
            "hourly:2026-10-19",
            "hourly:2026-10-28"
        ]
    );
    Ok(())
}

#[test]
fn calendar_rejects_invalid_inputs_but_clamps_a_prior_scope() -> Result<()> {
    let (db, _root) = database()?;
    let mut f = filter()?;
    for v in [
        json!({"speed_granularity":["second"]}),
        json!({"speed_window_start":["2026-02-29"]}),
        json!({"speed_window_start":["2026-10-1"]}),
        json!({"speed_window_start":["2026-10-04"]}),
        json!({"speed_window_scope":[f.scope],"speed_window_start":["2026-11-04"]}),
        json!({"speed_window_scope":["bad"]}),
    ] {
        assert!(speed(&db, &f, &serde_json::from_value(v)?).is_err());
    }
    f.scope = "range namespace";
    let q = serde_json::from_value(
        json!({"speed_window_start":["2026-10-04"],"speed_window_scope":["b".repeat(64)]}),
    )?;
    let (_, nav) = speed(&db, &f, &q)?;
    assert_eq!(nav["window_start"], "2026-10-05");
    assert_eq!(nav["scope"].as_str().unwrap().len(), 64);
    f.start_us = None;
    f.end_us = None;
    let report = speed_report_at(&db, &f, &Query::new(), parse_date("2026-11-10")?)?;
    assert_eq!(report.navigation["min_date"], "2026-10-28");
    assert_eq!(report.navigation["max_date"], "2026-11-10");
    Ok(())
}

#[test]
fn aliases_and_last_task_transition_precede_project_filter() -> Result<()> {
    let (db, _root) = database()?;
    db.execute_batch(
        "INSERT INTO ledger_transitions VALUES
       (2,'t','a','Old','wrong','Wrong','2026-11-01T06:00:00Z',100,'[]','[\"u\"]'),
       (3,'t','a','Old','last','Last','2026-11-02T12:00:00Z',100,'[]','[]')",
    )?;
    for (key, n) in [
        ("alias", 42),
        ("a", 42),
        ("new", 9),
        ("last", 7),
        ("wrong", 0),
    ] {
        let keys = [key.to_string()];
        let mut f = filter()?;
        f.projects = &keys;
        let report = speed_report(&db, &f, &Query::new())?;
        if n == 0 {
            assert!(report.summaries.is_empty());
        } else {
            assert_eq!(report.summaries.len(), 1);
            assert!(
                report
                    .summary("gpt-6.2-sol")
                    .contains(&format!(";{n} responses"))
            );
        }
        if key == "new" {
            f.transitions = false;
            assert!(speed_report(&db, &f, &Query::new())?.summaries.is_empty());
        }
    }
    Ok(())
}

#[test]
fn identity_precedence_gates_and_distinct_task_source_counts() -> Result<()> {
    let (db, _root) = database()?;
    db.execute_batch("UPDATE ledger_speed_facts SET reason='tool_execution_overlap' WHERE record_index IN (201,202);
        UPDATE ledger_speed_identities SET conflict=1 WHERE record_index=201;
        UPDATE ledger_speed_identities SET record_index=999 WHERE record_index IN (202,203);
        UPDATE ledger_speed_facts SET evidence_json=json_set(evidence_json,'$.usage[3]',499) WHERE record_index=204;
        UPDATE ledger_speed_facts SET evidence_json=json_set(evidence_json,'$.usage[3]',500) WHERE record_index=205;
        UPDATE ledger_usage_events SET model_id=1 WHERE model_id=2;")?;
    let r = speed_report(&db, &filter()?, &Query::new())?;
    for reason in [
        "conflicting response identity",
        "tool execution overlap",
        "equivalent duplicate",
        "short response",
    ] {
        assert!(r.html.contains(&format!("{reason}: 1")));
    }
    assert!(
        r.summary("gpt-6.2-sol")
            .contains("43 responses across 2 tasks")
    );
    assert!(r.html.contains("<td>16</td><td>2</td><td>2</td>"));
    Ok(())
}
