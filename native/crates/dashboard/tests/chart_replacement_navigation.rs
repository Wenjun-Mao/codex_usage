mod chart_replacement_ledger;
use anyhow::Result;
use chart_replacement_ledger::{Event, Ledger, between, contains, event, range};
use chrono::{DateTime, Utc};
use rusqlite::params;
use serde_json::{Value, json};
use usage_query::{Query, Selection};

fn fixture() -> Result<Ledger> {
    let projects: Vec<_> = (0..13).map(|n| format!("project-{n:02}")).collect();
    let mut rows = Vec::new();
    for (i, project) in projects.iter().enumerate() {
        for stamp in [
            "2026-09-28T10:00:00Z",
            "2026-10-01T10:00:00Z",
            "2026-10-08T10:00:00Z",
            "2026-10-09T10:00:00Z",
        ] {
            for model in [
                "gpt-6.1-sol",
                "gpt-6-luna",
                "codex-auto-review",
                "unknown-synthetic",
            ] {
                rows.push(Event {
                    project,
                    stamp,
                    ..event(model, (13 - i as i64) * 100)
                });
            }
        }
    }
    Ledger::new(&rows, |db| {
        for (i, used) in [10., 14., 18., 22., 21., 30., 34.].into_iter().enumerate() {
            let id = i64::try_from(i + 1)?;
            let stamp = "2026-10-06T12:00:00Z".parse::<DateTime<Utc>>()?
                + chrono::Duration::hours(12 * i as i64);
            db.execute(
                "insert into quota_reads values(?,null,?,'pro',null,'')",
                params![id, stamp.to_rfc3339()],
            )?;
            db.execute("insert into quota_observations values(?1,?2,?2,1,'codex',?3,'pro',?4,10080,unixepoch('2026-10-13T12:00:00Z'),null,null)",
                params![format!("capture:{id}"),stamp.to_rfc3339(),if i%2==0 {"primary"} else {"secondary"},used])?;
            db.execute(
                "insert into quota_provenance values(?,?,'live')",
                params![format!("capture:{id}"), format!("read:{id}")],
            )?;
        }
        Ok(())
    })
}

fn chart(page: &Value) -> &str {
    between(
        page["html"].as_str().unwrap(),
        r#"<section class="section usage-breakdown""#,
        "</section>",
    )
}

fn follow(db: &mut Ledger, page: &Value, select: impl Fn(&Value) -> bool) -> Result<Value> {
    let nav = &page["breakdown_navigation"];
    let action = nav["actions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| select(&a["state"]))
        .expect("issued action");
    assert_eq!(action["scope"], nav["scope"]);
    let mut q = range("30d");
    q.insert("breakdown_action".into(), vec![action.to_string()]);
    let next = db.report(&q)?;
    assert_eq!(next["breakdown_navigation"]["state"], action["state"]);
    Ok(next)
}

fn change(db: &mut Ledger, page: &Value, edits: Value) -> Result<Value> {
    let mut state = page["breakdown_navigation"]["state"].clone();
    for (key, value) in edits.as_object().unwrap() {
        state[key] = value.clone();
    }
    follow(db, page, |s| s == &state)
}

#[test]
fn selected_calendar_defaults_to_one_plot_in_each_range() -> Result<()> {
    let mut db = fixture()?;
    for (kind, grain, dates) in [
        ("today", "hourly", "2026-10-09 to 2026-10-09"),
        ("yesterday", "hourly", "2026-10-08 to 2026-10-08"),
        ("7d", "daily", "2026-10-03 to 2026-10-09"),
        ("30d", "daily", "2026-09-10 to 2026-10-09"),
        ("month", "daily", "2026-10-01 to 2026-10-31"),
        ("all", "daily", "2026-09-28 to 2026-10-09"),
        ("custom", "daily", "2026-09-01 to 2026-10-09"),
    ] {
        let mut q = range(kind);
        if kind == "custom" {
            q.insert("start_date".into(), vec!["2026-09-01".into()]);
            q.insert("end_date".into(), vec!["2026-10-09".into()]);
        }
        let page = db.report(&q)?;
        let s = &page["breakdown_navigation"]["state"];
        assert_eq!(s["basis"], "selected");
        assert_eq!(s["grain"], grain);
        assert_eq!(s["overlay"], "weekly");
        let panel = chart(&page);
        assert_eq!(panel.matches("<svg").count(), 1);
        assert_eq!(panel.matches(r#"aria-label="Time axis""#).count(), 1);
        assert!(
            panel.contains(&format!("Selected range: {dates}")),
            "{kind}"
        );
        assert!(!panel.contains("Current observed window"));
        assert!(!panel.contains("Full-range daily context"));
    }
    Ok(())
}

#[test]
fn day_drill_returns_to_the_same_daily_domain_without_hour_detail() -> Result<()> {
    let mut db = fixture()?;
    let first = db.report(&range("30d"))?;
    let hourly = follow(&mut db, &first, |s| s["detail"] == "day:2026-10-01")?;
    assert_eq!(hourly["breakdown_navigation"]["state"]["grain"], "hourly");
    assert!(chart(&hourly).contains("Exact detail"));
    let daily = change(&mut db, &hourly, json!({"grain":"daily","detail":""}))?;
    assert!(!chart(&daily).contains("Exact detail"));
    contains(
        chart(&daily),
        &[
            "Selected range: 2026-09-10 to 2026-10-09",
            "Daily selected range",
        ],
    );
    let domain =
        |p: &Value| between(chart(p), "data-start=", r#"aria-label="Time axis""#).to_owned();
    assert_eq!(domain(&daily), domain(&first));
    Ok(())
}

#[test]
fn project_legend_survives_grain_and_metric_switches() -> Result<()> {
    fn legend(page: &Value) -> &str {
        between(chart(page), r#"<div class="ub-legend">"#, "</div>")
    }
    let mut db = fixture()?;
    let page = db.report(&range("30d"))?;
    let first = change(&mut db, &page, json!({"group":"project"}))?;
    let key = legend(&first);
    assert_eq!(key.matches("<span>").count(), 11);
    assert!(key.contains("Other") && !key.contains("project-12"));
    let second = change(&mut db, &first, json!({"grain":"hourly","detail":""}))?;
    assert_eq!(legend(&second), key);
    let third = change(&mut db, &second, json!({"metric":"credits"}))?;
    let state = &third["breakdown_navigation"]["state"];
    assert_eq!(state["grain"], "hourly");
    assert_eq!(state["overlay"], "weekly");
    Ok(())
}

#[test]
fn account_key_is_separate_from_the_usage_key_above_the_plot() -> Result<()> {
    let page = fixture()?.report(&range("30d"))?;
    let panel = chart(&page);
    let key = r#"<div class="ub-legend">"#;
    assert_eq!(panel.matches(key).count(), 1);
    assert!(panel.find(key).unwrap() < panel.find("<svg").unwrap());
    contains(
        panel,
        &[
            "Weekly allowance remaining \u{b7} account-wide \u{b7} right axis",
            r#"class="ub-legend ub-meter-legend""#,
            r#"class="ub-account-point""#,
        ],
    );
    Ok(())
}

#[test]
fn review_explanation_is_folded_and_only_in_issued_audit() -> Result<()> {
    let mut db = fixture()?;
    let page = db.report(&range("30d"))?;
    assert!(!chart(&page).contains("Scope and continuity evidence"));
    let audit = follow(&mut db, &page, |s| {
        s["detail"].as_str().unwrap().starts_with("evidence:")
    })?;
    let disclosure = between(
        chart(&audit),
        "<details><summary>Scope and continuity evidence</summary>",
        "</details>",
    );
    contains(
        disclosure,
        &[
            "codex-auto-review approval checks are free for ChatGPT subscription use",
            "zero estimated credits, with tokens retained and API-excluded",
            "Earlier review pricing remains unknown",
        ],
    );
    assert!(!chart(&audit).contains("<details open><summary>Scope and continuity evidence"));
    Ok(())
}

#[test]
fn presentation_scope_tracks_both_toronto_clock_changes() -> Result<()> {
    let settings = json!({"timezone":"America/Toronto","auto_project_transitions":false});
    for (day, start, end, hours) in [
        (
            "2026-03-08",
            "2026-03-08T05:00:00Z",
            "2026-03-09T04:00:00Z",
            23,
        ),
        (
            "2026-11-01",
            "2026-11-01T04:00:00Z",
            "2026-11-02T05:00:00Z",
            25,
        ),
    ] {
        let now = format!("{day}T12:00:00Z").parse()?;
        let s = Selection::parse(&Query::new(), &settings, now)?;
        let scope = usage_dashboard::presentation_scope(&s, &json!(["test-ledger"]))?;
        let a = scope["day_start"].as_i64().unwrap();
        let b = scope["day_end"].as_i64().unwrap();
        assert_eq!(a, start.parse::<DateTime<Utc>>()?.timestamp());
        assert_eq!(b, end.parse::<DateTime<Utc>>()?.timestamp());
        assert!(a < now.timestamp() && now.timestamp() < b);
        assert_eq!(b - a, hours * 3600);
        assert_eq!(scope["ledger_instance"], "test-ledger");
        assert_eq!(scope["auto_transitions"], false);
    }
    Ok(())
}

#[test]
fn token_stacks_reserve_other_color_for_project_overflow() -> Result<()> {
    let mut db = fixture()?;
    let first = db.report(&range("30d"))?;
    let projects = change(&mut db, &first, json!({"group":"project"}))?;
    let tokens = change(&mut db, &projects, json!({"metric":"tokens"}))?;
    let svg = between(chart(&tokens), "<svg", "</svg>");
    for (color, name) in [("#087ea4", "project-00"), ("var(--model-7)", "Other")] {
        let marker = format!("fill=\"{color}\"><desc>");
        assert!(
            svg.split(&marker).skip(1).any(|s| s
                .split_once("</desc>")
                .unwrap()
                .0
                .contains(&format!(" | {name}: "))),
            "{name}"
        );
    }
    Ok(())
}

#[test]
fn balance_axis_discloses_the_observed_range_below_the_plot() -> Result<()> {
    let mut db = Ledger::new(&[event("gpt-6-sol", 100)], |db| {
        for i in 0..5 {
            let stamp = format!("2026-10-04T0{i}:00:00+00:00");
            db.execute(
                "insert into quota_reads values(?,null,?,'pro',null,'')",
                params![i + 1, stamp],
            )?;
            db.execute(
                "insert into credit_observations values(?,?,1,0,'')",
                params![i + 1, (10000 - i).to_string()],
            )?;
        }
        Ok(())
    })?;
    let mut q: Query = serde_json::from_value(
        json!({"range":["custom"],"start_date":["2026-10-04"],"end_date":["2026-10-05"]}),
    )?;
    let page = db.report(&q)?;
    let action = page["breakdown_navigation"]["actions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["state"]["overlay"] == "balance")
        .unwrap();
    q.insert("breakdown_action".into(), vec![action.to_string()]);
    let balance = db.report(&q)?;
    let (plot, below) = chart(&balance).split_once("</svg>").unwrap();
    assert!(plot.contains("<strong>Credit Balance</strong>"));
    assert_eq!(plot.matches(r#"class="ub-account-point""#).count(), 5);
    assert!(below.contains("observed range, not zero-based"));
    Ok(())
}

#[test]
fn inspection_keeps_missing_and_nonweekly_durations_outside_the_weekly_meter() -> Result<()> {
    // The probe crate's chart_replacement_publication test covers the writer
    // for these same three sequences. Pin the clock here for the issued action.
    for durations in [&[None, Some(10080)][..], &[None, Some(300)], &[Some(300)]] {
        let mut db = Ledger::new(&[event("gpt-6-sol", 100)], |db| {
            for (i, duration) in durations.iter().enumerate() {
                let id = i64::try_from(i + 1)?;
                let stamp = format!("2026-10-09T11:5{i}:00+00:00");
                let plan = if duration.is_none() { "" } else { "pro" };
                db.execute(
                    "insert into quota_reads values(?,null,?,?,null,'')",
                    params![id, stamp, plan],
                )?;
                db.execute("insert into quota_observations values(?1,?2,?2,1,'codex','primary',?3,?4,?5,unixepoch('2026-10-13T12:00:00Z'),null,null)",
                    params![format!("capture:{id}"),stamp,plan,30+i as i64,duration])?;
                db.execute(
                    "insert into quota_provenance values(?,?,'live')",
                    params![format!("capture:{id}"), format!("read:{id}")],
                )?;
            }
            Ok(())
        })?;
        let mut q = range("all");
        let first = db.report(&q)?;
        let action = first["breakdown_navigation"]["actions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["state"]["detail"] == "readings:2026-10-09")
            .unwrap();
        q.insert("breakdown_action".into(), vec![action.to_string()]);
        let detail = db.report(&q)?;
        assert_eq!(detail["breakdown_navigation"]["state"], action["state"]);
        let panel = chart(&detail);
        assert!(panel.contains("Weekly allowance remaining"));
        let table = between(panel, "Exact captured allowance readings", "</table>");
        assert_eq!(table.matches("<tr><td>").count(), durations.len());
        for (i, duration) in durations.iter().enumerate() {
            let series = match duration {
                None => "plan unavailable / duration unavailable".to_owned(),
                Some(d) => format!("pro / {d} min"),
            };
            let used = 30 + i;
            assert!(table.contains(&format!(
                "<tr><td>2026-10-09T11:5{i}:00+00:00</td>\
                 <td>codex / {series} / slot primary / Live probe</td>\
                 <td>{used}.0% used</td><td>1791892800</td><td>None</td></tr>"
            )));
        }
        assert_eq!(panel.matches("ub-meter-legend").count(), 1);
        let key = between(
            panel,
            r#"<div class="ub-legend ub-meter-legend">"#,
            "</div>",
        );
        let points = panel.matches(r#"class="ub-account-point""#).count();
        if durations.contains(&Some(10080)) {
            assert_eq!(points, 1);
            assert_eq!(key.matches("<span ").count(), 1);
            assert!(key.contains(">Latest: 69%</span>"));
        } else {
            assert!(
                panel.contains(
                    "Weekly overlay unavailable: no supported in-domain captured readings"
                )
            );
            assert!(key.is_empty());
            assert_eq!(points, 0);
        }
    }
    Ok(())
}
