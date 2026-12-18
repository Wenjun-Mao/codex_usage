mod common;
use anyhow::Result;
use common::*;
use rusqlite::Connection;
use serde_json::json;

fn meter(db: &Connection, stamp: &str, key: &str, limit: &str, used: f64) -> Result<()> {
    db.execute("insert into quota_observations values(?,?,?,1,?,'secondary','pro',?,10080,1794000000,42,null)",(key,stamp,stamp,limit,used))?;
    db.execute(
        "insert into quota_provenance values(?,'source','recovered')",
        [key],
    )?;
    Ok(())
}

#[test]
fn cross_midnight_context_marks_only_actual_neighbors() -> Result<()> {
    ledger(|db| {
        for (limit, prior, next) in [
            ("a", "2026-11-01T03:59:00Z", "2026-11-02T05:00:00Z"),
            ("b", "2026-10-28T03:59:00Z", "2026-11-05T05:00:00Z"),
        ] {
            for (i, (stamp, used)) in [
                (prior, 60.),
                ("2026-11-01T04:00:00Z", 10.),
                ("2026-11-01T10:00:00Z", 12.),
                ("2026-11-02T04:59:00Z", 25.),
                (next, 3.),
            ]
            .into_iter()
            .enumerate()
            {
                meter(db, stamp, &format!("{limit}{i}"), limit, used)?;
            }
        }
        let s = select(json!({"range":["today"]}))?;
        let (html, _) = show(db, &s, None)?;
        assert_eq!(html.matches("data-boundary=\"true\"").count(), 4);
        assert_eq!(html.matches("data-boundary=\"false\"").count(), 2);
        assert_eq!(html.matches("data-latest=\"true\"").count(), 2);
        Ok(())
    })
}

#[test]
fn weekly_series_conflicts_offsets_and_exact_source() -> Result<()> {
    ledger(|db| {
        for (t, key, limit, used) in [
            ("05:30", "a", "codex", 20.),
            ("06:30", "b", "codex", 25.),
            ("06:31", "c", "codex", 50.),
            ("06:31", "d", "codex", 52.),
            ("06:31", "e", "another-limit", 99.9999),
        ] {
            meter(db, &format!("2026-11-01T{t}:00Z"), key, limit, used)?;
        }
        db.execute(
            "insert into quota_provenance values('b','parsed-source','parsed')",
            [],
        )?;
        db.execute("insert into quota_observations values('missing','2026-11-01T07:00:00Z','2026-11-01T07:00:00Z',1,'codex','primary','',31,null,null,null,null)",[])?;
        let s = select(json!({"range":["today"]}))?;
        let (html, nav) = show(db, &s, None)?;
        assert_eq!(html.matches("<circle ").count(), 3);
        assert_eq!(html.matches("data-latest=\"true\"").count(), 2);
        assert!(
            html.find("codex · weekly").unwrap() < html.find("another-limit · weekly").unwrap()
        );
        assert!(html.contains(r#"background:#087ea4"></i>codex · weekly"#));
        assert!(html.contains(r#"background:var(--text)"></i>another-limit · weekly"#));
        for label in [
            "at 01:30 (UTC-04:00)",
            "at 01:30 (UTC-05:00)",
            "Historical task reading, Task reading",
            "another-limit · weekly · pro · &lt;0.01% remaining",
            "codex · weekly · pro · 75% remaining",
            "Conflicting account readings excluded",
            "cx=\"72.000\" cy=\"45.000\"",
        ] {
            assert!(html.contains(label), "missing {label}");
        }
        assert!(!html.contains("Exact captured allowance readings"));
        let state = action(&nav, json!({"detail":"readings:2026-11-01"}));
        let (detail, _) = show(db, &s, Some(&state))?;
        for label in [
            "Exact captured allowance readings",
            "50.0% used",
            "52.0% used",
            "2026-11-01T06:30:00Z",
            "plan unavailable / duration unavailable",
            "Recovered task snapshot, Task snapshot",
            "Conflicting account readings are disclosed in exact inspection",
        ] {
            assert!(detail.contains(label), "missing {label}");
        }
        Ok(())
    })
}

#[test]
fn tied_weekly_markers_paint_in_first_seen_series_order() -> Result<()> {
    ledger(|db| {
        meter(db, "2026-11-01T05:30:00Z", "first", "codex", 20.)?;
        // Both key order and the final capture order put another-limit first.
        // The reference paints it last, on top of the coincident Codex marker.
        let at = "2026-11-01T06:30:00Z";
        meter(db, at, "a", "another-limit", 34.)?;
        meter(db, at, "b", "codex", 34.)?;
        let (html, _) = show(db, &select(json!({"range":["today"]}))?, None)?;
        let latest: Vec<_> = html
            .split(r#"<circle class="ub-account-point""#)
            .skip(1)
            .map(|mark| mark.split_once("</circle>").unwrap().0)
            .filter(|mark| mark.contains(r#"data-latest="true""#))
            .collect();
        assert_eq!(latest.len(), 2);
        assert!(
            latest
                .iter()
                .all(|m| m.contains(r#"cx="72.000" cy="61.200""#))
        );
        assert!(latest[0].contains("Codex · Pro") && latest[0].contains("#087ea4"));
        assert!(latest[1].contains("another-limit · Pro") && latest[1].contains("var(--text)"));
        Ok(())
    })
}

#[test]
fn same_time_display_identity_keeps_provenance_and_raw_inspection_keeps_every_reading() -> Result<()>
{
    for count in [3, 10] {
        ledger(|db| {
            for i in 0..count {
                meter(db, "2026-11-01T05:30:00Z", &format!("v{i}"), "codex", 22.)?;
            }
            db.execute(
                "update quota_provenance set provenance='parsed' where observation_key='v0'",
                [],
            )?;
            db.execute(
                "update quota_observations set slot='primary' where observation_key='v2'",
                [],
            )?;
            let s = select(json!({"range":["today"]}))?;
            let (html, nav) = show(db, &s, None)?;
            assert_eq!(html.matches("<circle ").count(), 2);
            assert!(html.contains("Historical task reading, Task reading"));
            assert!(!html.contains("Conflicting account readings"));
            let detail = action(&nav, json!({"detail":"readings:2026-11-01"}));
            let (html, _) = show(db, &s, Some(&detail))?;
            assert_eq!(html.matches("22.0% used").count(), count);
            assert_eq!(
                html.matches("slot secondary / Recovered task snapshot, Task snapshot")
                    .count(),
                count - 1
            );
            assert_eq!(
                html.matches("slot primary / Recovered task snapshot")
                    .count(),
                1
            );
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn inspected_capture_is_right_closed_and_never_changes_calendar() -> Result<()> {
    ledger(|db| {
        let a = "2026-10-30T12:00:00Z";
        let b = "2026-10-30T13:00:00Z";
        meter(db, a, "a", "codex", 5.)?;
        meter(db, b, "b", "codex", 6.)?;
        event(db, 1, a, 1, 111)?;
        event(db, 1, b, 1, 222)?;
        event(db, 2, "2026-10-30T13:00:00.000001Z", 1, 333)?;
        event(db, 3, "2026-11-01T06:00:00Z", 1, 444)?;
        let s = select(json!({"range":["today"]}))?;
        let (html, nav) = show(db, &s, None)?;
        assert!(!html.contains("Scope and continuity evidence") && !html.contains("window:"));
        let state = &nav["actions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| {
                a["state"]["detail"]
                    .as_str()
                    .unwrap()
                    .starts_with("evidence:window:")
            })
            .unwrap()["state"];
        let (html, audit) = show(db, &s, Some(state))?;
        let inspection = html
            .split("Capture-causal interval inspection")
            .nth(1)
            .unwrap()
            .split("</table>")
            .next()
            .unwrap();
        assert!(
            inspection.contains("No selected-range usage") && inspection.contains("<td>222</td>")
        );
        assert!(!inspection.contains("<td>333</td>"));
        assert!(html.contains("Selected range totals: 444 tokens"));
        assert!(
            !audit["actions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|a| a["state"]["project"] == "p01")
        );
        Ok(())
    })
}

#[test]
fn axis_titles_preserve_recorded_decimal_precision() -> Result<()> {
    ledger(|db| {
        db.execute_batch(
            "insert into quota_reads values(1,null,'2026-11-01T05:00:00Z','pro',null,''),
            (2,null,'2026-11-01T06:00:00Z','pro',null,'');
            insert into credit_observations values(1,'8861.625',1,0,''),(2,'8860.500',1,0,'');",
        )?;
        let s = select(json!({"range":["today"]}))?;
        let (_, nav) = show(db, &s, None)?;
        let balance = action(&nav, json!({"overlay":"balance"}));
        let (html, _) = show(db, &s, Some(&balance))?;
        for exact in ["8861.625", "8861.0625", "8860.500"] {
            assert!(html.contains(&format!(r#"title="{exact} credits""#)));
        }
        assert!(html.contains("Axis offset: +8860.500 credits"));
        Ok(())
    })
}

#[test]
fn balances_retain_tiny_movements_and_crossing_intervals() -> Result<()> {
    ledger(|db| {
        for (i, (stamp, balance)) in [
            ("2026-10-31T23:00:00Z", "999999999999999999.99"),
            ("2026-11-01T05:00:00Z", "1000000000000000000"),
            (
                "2026-11-01T06:00:00Z",
                "999999999999999999.999999999999999999",
            ),
            ("2026-11-02T05:00:00Z", "999999999999999999.95"),
        ]
        .iter()
        .enumerate()
        {
            db.execute(
                "insert into quota_reads values(?,null,?,'pro',null,'')",
                (i as i64, stamp),
            )?;
            db.execute(
                "insert into credit_observations values(?,?,1,0,'')",
                (i as i64, balance),
            )?;
        }
        let s = select(json!({"range":["today"]}))?;
        let (_, nav) = show(db, &s, None)?;
        let balance = action(&nav, json!({"overlay":"balance"}));
        let (html, nav) = show(db, &s, Some(&balance))?;
        assert_eq!(html.matches("<circle ").count(), 2);
        assert!(html.contains("Axis offset: +999999999999999999.999999999999999999 credits"));
        assert!(html.contains("999999999999999999.9999999999999999995 credits"));
        assert!(html.contains("cy=\"180.000\"") && html.contains("cy=\"0.000\""));
        assert!(html.contains("10<sup>-18</sup>"));
        let readings = action(&nav, json!({"detail":"readings:2026-11-01"}));
        let (html, _) = show(db, &s, Some(&readings))?;
        assert!(html.contains("Net decrease -0.000000000000000001 credits"));
        assert!(html.contains("Increase +0.01 credits"));
        assert_eq!(html.matches("boundary-crossing, unallocatable").count(), 2);
        Ok(())
    })
}

#[test]
fn only_compatible_calibrated_capture_gets_percentage_contributions() -> Result<()> {
    for variant in ["priced", "unknown", "saturated"] {
        ledger(|db| {
            for i in 0..=5 {
                let at = format!("2026-11-01T{:02}:00:00Z", 9 + i);
                let key = format!("m{i}");
                let used = if i == 5 && variant == "saturated" {
                    100.
                } else {
                    10. + i as f64 * 4.
                };
                meter(db, &at, &key, "codex", used)?;
                db.execute(
                    "insert into quota_reads values(?,null,?,'pro',null,'')",
                    (i, &at),
                )?;
                db.execute(
                    "insert into quota_provenance values(?,?,'live')",
                    (&key, format!("read:{i}")),
                )?;
                event(
                    db,
                    1,
                    &at,
                    if i == 3 && variant == "unknown" { 2 } else { 1 },
                    100_000,
                )?;
            }
            let s = select(json!({"range":["today"]}))?;
            let (normal, nav) = show(db, &s, None)?;
            assert_eq!(nav["evidence_state"]["probe_status"], "fresh");
            assert!(
                normal.contains("calendar membership differs") && !normal.contains("pp estimated")
            );
            let audit = &nav["actions"]
                .as_array()
                .unwrap()
                .iter()
                .find(|a| {
                    a["state"]["detail"]
                        .as_str()
                        .unwrap()
                        .starts_with("evidence:window:")
                })
                .unwrap()["state"];
            let (html, _) = show(db, &s, Some(audit))?;
            assert!(html.contains("<td>500,000</td>"));
            assert!(html.contains("Selected range totals: 600 K tokens"));
            if variant == "priced" {
                assert!(html.contains("20 pp estimated"));
                assert!(html.contains("Current window retrospective fit"));
            } else {
                assert!(!html.contains("pp estimated"));
                assert!(html.contains(if variant == "unknown" {
                    "unknown interval cost"
                } else {
                    "full-meter / credit-funded cutoff"
                }));
            }
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn all_time_uses_trusted_account_extent_but_latest_visible_activity() -> Result<()> {
    ledger(|db| {
        event(db, 1, "2026-10-18T05:30:00Z", 1, 11)?;
        event(db, 2, "2026-11-01T05:30:00Z", 1, 22)?;
        event(db, 3, "2026-09-01T00:00:00Z", 1, 33)?;
        db.execute(
            "update ledger_usage_events set generation_id=2 where task_id='p03'",
            [],
        )?;
        meter(db, "2026-10-25T11:45:00Z", "x", "codex", 10.)?;
        let s = select(json!({"range":["all"],"project_key":["p01"]}))?;
        let (html, nav) = show(db, &s, None)?;
        assert_eq!(nav["state"]["day"], "2026-10-25");
        assert!(html.contains("Selected range: 2026-10-18 to 2026-11-01"));
        assert!(html.contains("Selected range totals: 11 tokens"));
        assert_eq!(html.matches("class=\"ub-hover-target\"").count(), 15);
        assert_eq!(html.matches("<circle ").count(), 1);
        let drill = action(
            &nav,
            json!({"grain":"hourly","day":"2026-10-18","detail":"day:2026-10-18"}),
        );
        let (html, hourly) = show(db, &s, Some(&drill))?;
        assert!(html.contains("2026-10-18 01:30:00 -0400"));
        action(&hourly, json!({"detail":"hour:2026-10-18T05:00:00+00:00"}));
        assert!(!html.contains("<circle "));
        Ok(())
    })
}

#[test]
fn missing_unlimited_and_conflicting_balance_captures_are_not_zero() -> Result<()> {
    ledger(|db| {
        let s = select(json!({"range":["today"]}))?;
        db.execute_batch(
            "insert into quota_reads values(1,null,'2026-11-01T06:30:00Z','pro',null,''),
            (2,null,'2026-11-01T06:30:00Z','pro',null,'');
            insert into credit_observations values(2,'300',1,1,'');",
        )?;
        let (_, nav) = show(db, &s, None)?;
        let balance = action(&nav, json!({"overlay":"balance"}));
        let (_, nav) = show(db, &s, Some(&balance))?;
        let readings = action(&nav, json!({"detail":"readings:2026-11-01"}));
        let (missing, _) = show(db, &s, Some(&readings))?;
        assert!(!missing.contains("<circle "));
        assert!(missing.contains("No finite valid balances among in-domain captures"));
        assert!(missing.contains("balance Unlimited credits"));
        assert!(missing.contains("balance Unknown credits"));
        db.execute_batch(
            "update credit_observations set unlimited=0;
            insert into credit_observations values(1,'350',1,0,'');",
        )?;
        let (conflicting, _) = show(db, &s, Some(&balance))?;
        assert_eq!(conflicting.matches("data-latest=\"true\"").count(), 2);
        assert!(conflicting.contains("Conflicting latest captures"));
        assert!(!conflicting.contains("Latest:"));
        Ok(())
    })
}

#[test]
fn a_repeated_conflict_still_defines_the_next_weekly_boundary() -> Result<()> {
    ledger(|db| {
        // The final repeated 23 is the actual predecessor of 22. All
        // readings at the conflicting stamp stay out of the plotted series.
        for (i, used) in [23., 20., 21., 22., 23.].into_iter().enumerate() {
            meter(
                db,
                "2026-11-01T15:59:57Z",
                &format!("conflict-{i}"),
                "codex",
                used,
            )?;
        }
        meter(db, "2026-11-01T15:59:58Z", "next", "codex", 22.)?;
        meter(db, "2026-11-01T16:00:10Z", "last", "codex", 22.)?;
        let s = select(json!({"range":["today"]}))?;
        let (html, _) = show(db, &s, None)?;
        assert_eq!(html.matches("<circle ").count(), 2);
        assert_eq!(html.matches("data-boundary=\"true\"").count(), 1);
        assert!(html.contains("Conflicting account readings excluded"));
        Ok(())
    })
}
