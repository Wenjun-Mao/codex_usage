//! Check the public summary, tooltips and evidence rows over retained facts.
use anyhow::Result;
use chrono::{DateTime, Utc};
use serde_json::json;
use usage_metrics::{Filter, speed_report_at};
use usage_query::Query;

fn selection(start: i64, end: i64, timezone: chrono_tz::Tz) -> Filter<'static> {
    Filter {
        start_us: Some(start),
        end_us: Some(end),
        timezone,
        projects: &[],
        transitions: true,
        theme: "day",
        scope: "speed labels",
    }
}

#[test]
fn sample_gates_use_the_pooled_median_and_distinct_contributors() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = usage_ledger::open_writer(&dir.path().join("private/test.db"))?;
    db.execute_batch(include_str!("fixture.sql"))?;
    // The first 20 records share one instant, task and source. Permute the
    // odd rates so selecting the middle row is not a median computation.
    let instant = "2026-10-28T12:00:00Z".parse::<DateTime<Utc>>()?;
    let start = instant.timestamp_micros();
    let filter = selection(start, start + 1, chrono_tz::UTC);
    let query: Query = serde_json::from_value(json!({"range":["today"]}))?;
    for (n, median, small) in [
        (0, None, false),
        (4, None, false),
        (5, Some(5), true),
        (19, Some(19), true),
        (20, Some(20), false),
    ] {
        for i in 0..20 {
            let rate = 2 * ((i + 2) % n.max(1)) + 1;
            let reason = if i < n { "" } else { "missing_tool_interval" };
            db.execute(
                "update ledger_speed_facts set reason=?1,
                evidence_json=json_set(evidence_json,'$.end_ms',600000.0/?2)
                where record_index=?3",
                (reason, rate, 101 + i),
            )?;
        }
        let tx = db.unchecked_transaction()?;
        let r = speed_report_at(&tx, &filter, &query, instant.date_naive())?;
        let label = r.summary("gpt-6.2-sol");
        assert_eq!(label.contains("Small sample"), small, "n={n}");
        assert_eq!(r.html.contains("speed-point-small"), small, "n={n}");
        match median {
            None => {
                assert!(label.contains("Unavailable"));
                assert!(!r.html.contains("speed-detail-"));
            }
            Some(m) => {
                assert!(label.contains(&format!("Median speed: {m}.0 tokens/s")));
                assert_eq!(r.html.matches(r#"<tr id="speed-detail-"#).count(), 1);
                assert!(
                    r.html
                        .contains(&format!("<td>2026-10-28T12:00:00+00:00</td><td>{m}.0</td>"))
                );
                assert!(
                    r.html
                        .contains(&format!("<td>{n}</td><td>1</td><td>1</td></tr>"))
                );
            }
        }
        tx.commit()?;
    }
    Ok(())
}

#[test]
fn local_date_and_offset_survive_in_tooltips_and_evidence() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = usage_ledger::open_writer(&dir.path().join("private/test.db"))?;
    db.execute_batch(include_str!("fixture.sql"))?;
    for (zone, bucket, expected) in [
        ("UTC", "2026-10-17", "Oct 17, 2026"),
        (
            "America/Toronto",
            "2026-10-17T20:00:00-04:00",
            "Oct 17, 2026 at 20:00 (UTC-04:00)",
        ),
        (
            "America/Toronto",
            "2026-11-01T01:00:00-04:00",
            "Nov 1, 2026 at 01:00 (UTC-04:00)",
        ),
        (
            "America/Toronto",
            "2026-11-01T01:00:00-05:00",
            "Nov 1, 2026 at 01:00 (UTC-05:00)",
        ),
        (
            "Asia/Kathmandu",
            "2026-10-17T20:00:00+05:45",
            "Oct 17, 2026 at 20:00 (UTC+05:45)",
        ),
        (
            "Australia/Adelaide",
            "2026-10-17T20:00:00+10:30",
            "Oct 17, 2026 at 20:00 (UTC+10:30)",
        ),
        (
            "UTC",
            "2026-10-17T00:00:00+00:00",
            "Oct 17, 2026 at 00:00 (UTC+00:00)",
        ),
        (
            "UTC",
            "2026-10-08T12:00:00+00:00",
            "Oct 8, 2026 at 12:00 (UTC+00:00)",
        ),
    ] {
        let daily = bucket.len() == 10;
        let at = if daily {
            "2026-10-17T00:00:00Z"
        } else {
            bucket
        };
        let us = DateTime::parse_from_rfc3339(at)?.timestamp_micros();
        let tx = db.unchecked_transaction()?;
        tx.execute(
            "update ledger_speed_facts set timestamp_us=? where record_index between 101 and 120",
            [us],
        )?;
        tx.execute("update ledger_usage_events set timestamp_us=?,timestamp=? where event_id between 101 and 120",(us,at))?;
        let filter = selection(us, us + 1, zone.parse()?);
        let mode = if daily { "daily" } else { "hourly" };
        let q = Query::from([("speed_granularity".into(), vec![mode.into()])]);
        let report = speed_report_at(&tx, &filter, &q, usage_query::parse_date(&bucket[..10])?)?;
        let html = report.html;
        assert!(
            html.contains(&format!("<span>{expected}</span>")),
            "{bucket}"
        );
        assert!(html.contains(&format!("&#10;{expected}&#10;")));
        assert!(html.contains(&format!("<td>{bucket}</td>")));
        if !daily {
            assert!(html.contains("Hourly detail &middot; 1 of 1 day"));
            assert!(!html.contains(r#"class="speed-overview""#));
            assert!(html.contains("href=\"#speed-detail-0\""));
        }
        tx.rollback()?;
    }
    Ok(())
}

#[test]
fn an_empty_hourly_page_retains_the_global_overview_and_latest_jump() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = usage_ledger::open_writer(&dir.path().join("private/test.db"))?;
    db.execute_batch(include_str!("fixture.sql"))?;
    let tx = db.unchecked_transaction()?;
    for (day, start) in [("2026-10-07", 101), ("2026-10-08", 111)] {
        let at = format!("{day}T12:00:00Z");
        let us = at.parse::<DateTime<Utc>>()?.timestamp_micros();
        tx.execute("update ledger_usage_events set timestamp=?,timestamp_us=? where event_id between ? and ?",
            (at,us,start,start+9))?;
        tx.execute(
            "update ledger_speed_facts set timestamp_us=? where record_index between ? and ?",
            (us, start, start + 9),
        )?;
    }
    let filter = selection(
        "2026-09-09T00:00:00Z"
            .parse::<DateTime<Utc>>()?
            .timestamp_micros(),
        "2026-10-09T00:00:00Z"
            .parse::<DateTime<Utc>>()?
            .timestamp_micros(),
        chrono_tz::UTC,
    );
    let q = serde_json::from_value(json!({"range":["30d"],"speed_granularity":["hourly"],
        "speed_window_start":["2026-09-18"]}))?;
    let snapshot = usage_metrics::SpeedSnapshot::read(
        &tx,
        &filter,
        &q,
        usage_query::parse_date("2026-10-08")?,
    )?;
    let page = snapshot.report()?;
    let html = page.html;
    for label in [
        "Daily overview",
        "Sep 9 - Oct 8, 2026",
        "Hourly detail &middot; 7 of 30 days",
        "No measurable speed in this window.",
        "Latest week</a>",
        "%222026-10-02%22",
        r#"class="speed-selection""#,
        r#"data-speed-tip="overview-0""#,
        r#"data-speed-tip="overview-1""#,
    ] {
        assert!(html.contains(label), "{label}");
    }
    assert!(!html.contains(r#"class="speed-chart""#) && !html.contains("href=\"#speed-detail-"));
    let latest = snapshot.navigate(&Query::from([(
        "speed_window_start".into(),
        vec!["2026-10-02".into()],
    )]))?;
    assert_eq!(latest.navigation["window_end"], "2026-10-08");
    assert_eq!(latest.navigation["min_date"], page.navigation["min_date"]);
    assert_eq!(latest.html.matches("href=\"#speed-detail-").count(), 2);
    Ok(())
}
