mod common;
use anyhow::Result;
use common::*;
use serde_json::json;
use usage_account::{Engine, Snapshot};
use usage_query::Selection;

fn today() -> Result<Selection> {
    Selection::parse(
        &serde_json::from_value(json!({"range":["today"]}))?,
        &json!({"timezone":"America/Toronto"}),
        "2026-12-17T12:00:00Z".parse()?,
    )
}

#[test]
fn titles_and_axis_ticks_match_the_23_hour_calendar() -> Result<()> {
    ledger(|db| {
        let s = select(
            json!({"range":["custom"],"start_date":["2026-03-08"],"end_date":["2026-03-08"]}),
        )?;
        event(db, 1, "2026-03-08T08:00:00Z", 1, 39670)?;
        let (_, nav) = show(db, &s, None)?;
        let tokens = action(&nav, json!({"metric":"tokens"}));
        let (html, nav) = show(db, &s, Some(&tokens))?;
        assert!(html.contains(r#"title="40000.0 tokens">40 K"#));
        assert!(html.contains(r#"title="0 tokens">0"#));
        assert!(!html.contains("data-usd=") && !html.contains("data-credits="));
        let hourly = action(&nav, json!({"grain":"hourly"}));
        let (html, nav) = show(db, &s, Some(&hourly))?;
        assert!(html.contains(r#"style="left:26.087%""#));
        let raw = action(&nav, json!({"detail":"readings:2026-03-08"}));
        let (html, _) = show(db, &s, Some(&raw))?;
        assert_eq!(html.matches("Weekly overlay unavailable").count(), 2);
        Ok(())
    })
}

fn descs(html: &str) -> Vec<&str> {
    html.split("<desc>")
        .skip(1)
        .map(|s| s.split_once("</desc>").unwrap().0)
        .collect()
}

#[test]
fn complete_segment_and_empty_bucket_match_reference() -> Result<()> {
    ledger(|db| {
        db.execute("insert into ledger_models values(4,'gpt-5.4')", [])?;
        event(db, 1, "2026-12-17T05:00:00Z", 4, 124_000)?;
        let (html, _) = show(db, &today()?, None)?;
        let marks = descs(&html);
        assert_eq!(marks.len(), 24);
        assert_eq!(
            marks[0],
            "2026-12-17 00:00:00 -0500 | gpt-5.4: $0.31 | gpt-5.4: $0.31"
        );
        assert_eq!(
            marks[1],
            "Inspect 2026-12-17 01:00:00 -0500 | total $0 | No captured local usage; not measured zero workload | no captured local usage; not proof of zero account workload"
        );
        assert!(html.contains(
            r#"aria-label="Inspect 2026-12-17 00:00:00 -0500 | Total $0.31 | gpt-5.4: $0.31""#
        ));
        assert!(html.contains(r#"aria-label="Inspect 2026-12-17 01:00:00 -0500 | Total $0 | ""#));
        assert!(html.contains(r#"<span class="ub-hover-note">No captured local usage; not proof of zero account workload</span>"#));
        Ok(())
    })
}

#[test]
fn incomplete_and_tiny_marks_use_full_escaped_composition() -> Result<()> {
    ledger(|db| {
        db.execute("insert into ledger_models values(4,'gpt-5.4')", [])?;
        for (model, tokens) in [(4, 124_000), (1, 1), (2, 42), (3, 33)] {
            event(db, 1, "2026-12-17T05:30:00Z", model, tokens)?;
        }
        let s = today()?;
        let (html, nav) = show(db, &s, None)?;
        let details = "gpt-5.4: $0.31; gpt-6.1-sol: $0.000002; unknown&lt;model&gt;: Unpriced; codex-auto-review: API-excluded";
        let ctx = "2026-12-17 00:00:00 -0500";
        let marks = descs(&html);
        assert_eq!(marks[0], format!("{ctx} | gpt-5.4: $0.31 | {details}"));
        assert_eq!(
            marks[1],
            format!("{ctx} | gpt-6.1-sol: $0.000002 | {details} (below chart resolution)")
        );
        assert_eq!(
            marks[2],
            format!("{ctx} | {details} | Unknown or API-excluded cost; not zero")
        );
        assert!(html.contains(&format!("Inspect {ctx} | Known total $0.31 | {details} | Unknown or API-excluded values; not zero")));
        let state = action(&nav, json!({"metric":"credits"}));
        let (html, _) = show(db, &s, Some(&state))?;
        assert!(descs(&html)[2].ends_with("unknown&lt;model&gt;: Unpriced; codex-auto-review: 0 credits | Unknown estimated credits; not known zero"));
        assert!(!html.contains("unknown<model>"));
        Ok(())
    })
}

#[test]
fn grouped_other_keeps_each_member_and_distinct_real_sentinel() -> Result<()> {
    ledger(|db| {
        db.execute(
            "insert into ledger_projects values(1,'__other_projects__','Real Other','[]','git')",
            [],
        )?;
        for id in 1..=12 {
            event(db, id, "2026-12-17T05:30:00Z", 1, 13 - id)?;
            event(db, id, "2026-12-17T05:40:00Z", 2, 1)?;
        }
        let s = today()?;
        let (_, nav) = show(db, &s, None)?;
        let (_, nav) = show(db, &s, Some(&action(&nav, json!({"metric":"tokens"}))))?;
        let group = action(&nav, json!({"group":"project"}));
        let (html, nav) = show(db, &s, Some(&group))?;
        let context = "2026-12-17 00:00:00 -0500";
        let details = (1..=12)
            .map(|id| {
                let name = if id == 1 {
                    "Real Other".into()
                } else {
                    format!("Project &lt;{id}&gt;")
                };
                format!("{name}: {} tokens", 14 - id)
            })
            .collect::<Vec<_>>()
            .join("; ");
        let marks = descs(&html);
        assert_eq!(
            marks[0],
            format!("{context} | Real Other: 13 tokens | {details}")
        );
        assert_eq!(
            marks[10],
            format!("{context} | Other: 5 tokens | {details}")
        );
        let hover = html
            .split_once("aria-label=\"Inspect ")
            .unwrap()
            .1
            .split_once('"')
            .unwrap()
            .0;
        assert!(hover.contains("Real Other: 13 tokens") && hover.ends_with("Other: 5 tokens"));
        assert!(!hover.contains("Project &lt;11&gt;"));
        let daily = action(&nav, json!({"grain":"daily"}));
        let (html, nav) = show(db, &s, Some(&daily))?;
        assert_eq!(
            descs(&html)[10],
            format!("2026-12-17 | Other: 5 tokens | {details}")
        );
        let real = action(&nav, json!({"project":"__other_projects__"}));
        let (html, _) = show(db, &s, Some(&real))?;
        assert_eq!(
            descs(&html),
            ["2026-12-17 | Real Other: 13 tokens | Real Other: 13 tokens"]
        );
        Ok(())
    })
}

#[test]
fn selected_order_ignores_filtered_projects_and_clock_order() -> Result<()> {
    ledger(|db| {
        // Project 2 has the same models but a different encounter order.
        event(db, 2, "2026-12-17T05:00:00Z", 3, 7)?;
        event(db, 2, "2026-12-17T05:00:00Z", 1, 9)?;
        event(db, 1, "2026-12-17T05:40:00Z", 1, 11)?;
        event(db, 1, "2026-12-17T05:25:00Z", 3, 12)?;
        let mut s = today()?;
        s.projects = vec!["p01".into()];
        let (_, nav) = show(db, &s, None)?;
        let (html, nav) = show(db, &s, Some(&action(&nav, json!({"metric":"tokens"}))))?;
        let details = "gpt-6.1-sol: 11 tokens; codex-auto-review: 12 tokens";
        assert!(descs(&html)[0].ends_with(&format!("gpt-6.1-sol: 11 tokens | {details}")));
        let (html, _) = show(db, &s, Some(&action(&nav, json!({"grain":"daily"}))))?;
        assert_eq!(
            descs(&html)[1],
            format!("2026-12-17 | codex-auto-review: 12 tokens | {details}")
        );
        Ok(())
    })
}

#[test]
fn mixed_filters_follow_source_key_then_record_index() -> Result<()> {
    ledger(|db| {
        db.execute_batch(r#"
            insert into ledger_sources(source_id,source_key,path,session_dir,storage_state,
                source_device,source_inode,size_bytes,mtime_ns,last_seen_at,is_missing,is_stale,stale_reason,error)
                values(2,'a','/a','/','active','dev','ino2',0,0,'',0,0,'','');
            insert into ledger_generations(generation_id,source_id,generation_key,generation_number,status,
                captured_size,captured_mtime_ns,head_sha256,boundary_sha256,record_count,captured_at)
                values(3,2,'a',1,'trusted',0,0,'','',2,'');
            insert into ledger_projects values(1,'a','Alpha','[]','git'),(2,'b','Beta','[]','git');
        "#)?;
        event(db, 3, "2026-11-01T04:00:00Z", 3, 50)?;
        event(db, 2, "2026-11-01T05:00:00Z", 3, 31)?;
        event(db, 1, "2026-11-01T06:30:00Z", 2, 22)?;
        event(db, 1, "2026-11-01T06:00:00Z", 1, 16)?;
        db.execute(
            "update ledger_usage_events set generation_id=3 where context_id=1",
            [],
        )?;
        let first = "unknown&lt;model&gt;: 22 tokens; gpt-6.1-sol: 16 tokens";
        for (projects, suffix) in [
            (json!(["b", "a", "a"]), "; codex-auto-review: 31 tokens"),
            (json!([" a "]), ""),
        ] {
            let s = select(json!({"range":["custom"],"start_date":["2026-11-01"],
                "end_date":["2026-11-01"],"project_key":projects}))?;
            let (_, nav) = show(db, &s, None)?;
            let (html, _) = show(db, &s, Some(&action(&nav, json!({"metric":"tokens"}))))?;
            assert_eq!(
                descs(&html)[0],
                format!("2026-11-01 | unknown&lt;model&gt;: 22 tokens | {first}{suffix}")
            );
            assert!(!html.contains("Project &lt;3&gt;"));
        }
        Ok(())
    })
}

#[test]
fn resolved_source_order_needs_no_second_event_lookup() -> Result<()> {
    ledger(|db| {
        let mut s = today()?;
        s.projects = vec!["p01".into(), "p02".into()];
        db.execute(
            "insert into ledger_transitions values(1,'p01','p01','One','z','Moved',
            '2026-12-17T05:00:00Z',100,'[]','[]')",
            [],
        )?;
        // The excluded project and the clock order would both put review first.
        event(db, 3, "2026-12-17T05:00:00Z", 3, 7)?;
        event(db, 1, "2026-12-17T05:55:00Z", 1, 11)?;
        event(db, 2, "2026-12-17T05:10:00Z", 3, 20)?;
        event(db, 2, "2026-12-17T05:05:00Z", 1, 30)?;
        event(db, 1, "2026-12-17T05:00:00Z", 3, 40)?;
        event(db, 1, "2026-12-17T05:56:00Z", 1, 5)?;
        let snapshot = Snapshot {
            connection: db,
            file_id: "projection",
            revision: 1,
            complete: true,
            now: s.now.timestamp(),
        };
        Engine::default().visit(snapshot, |account| {
            let data = usage_query::summarize(db, &s, account.prices())?;
            let day = &data.days[&s.today];
            assert_eq!(data.all.total.responses, 5);
            assert_eq!(
                day.projects.keys().map(String::as_str).collect::<Vec<_>>(),
                ["p02", "z"]
            );
            assert_eq!(day.projects["z"].first_seen, 0);
            assert_eq!(day.projects["p02"].first_seen, 1);
            assert_eq!(day.models["gpt-6.1-sol"].first_seen, 0);
            assert_eq!(
                day.occurrences[&(0, -18000)]["z"]["gpt-6.1-sol"].first_seen,
                0
            );
            assert_eq!(data.projects["z"].models["codex-auto-review"].first_seen, 3);

            // Hide the synthetic source table while keeping the same read snapshot.
            db.execute_batch("create temp view ledger_usage_events as select 1 as blocked")?;
            let render = |state| {
                usage_chart::render(
                    db,
                    &s,
                    &data,
                    account,
                    usage_chart::Presentation {
                        complete: true,
                        compact: false,
                    },
                    "projection",
                    state,
                )
            };
            let (_, nav) = render(None)?;
            let tokens = action(&nav, json!({"metric":"tokens"}));
            let (html, nav) = render(Some(&tokens))?;
            assert!(
                descs(&html)[0].ends_with("gpt-6.1-sol: 46 tokens; codex-auto-review: 60 tokens")
            );
            let grouped = action(&nav, json!({"group":"project"}));
            let (html, _) = render(Some(&grouped))?;
            assert!(descs(&html)[0].ends_with("Moved: 56 tokens; Project &lt;2&gt;: 50 tokens"));
            let ranked = action(&nav, json!({"view":"project"}));
            let (html, _) = render(Some(&ranked))?;
            assert!(
                html.find("Moved | gpt-6.1-sol").unwrap()
                    < html.find("Moved | codex-auto-review").unwrap()
            );
            let daily = action(&nav, json!({"grain":"daily"}));
            let (_, daily_nav) = render(Some(&daily))?;
            let drill = action(&daily_nav, json!({"project":"z"}));
            let (html, _) = render(Some(&drill))?;
            assert!(
                descs(&html)[0].ends_with("gpt-6.1-sol: 16 tokens; codex-auto-review: 40 tokens")
            );
            Ok(())
        })
    })
}

#[test]
fn other_models_follow_rank_then_first_occurrence_not_alphabetical_order() -> Result<()> {
    ledger(|db| {
        let at = "2026-12-17T05:30:00Z";
        for p in 1..=10 {
            event(db, p, at, 1, 100)?;
        }
        event(db, 12, at, 3, 3)?;
        event(db, 12, at, 2, 2)?;
        event(db, 11, at, 2, 10)?;
        event(db, 11, at, 1, 5)?;
        let s = today()?;
        let (_, nav) = show(db, &s, None)?;
        let (_, nav) = show(db, &s, Some(&action(&nav, json!({"metric":"tokens"}))))?;
        let (html, _) = show(db, &s, Some(&action(&nav, json!({"view":"project"}))))?;
        let titles = html
            .split("title=\"Other | ")
            .skip(1)
            .map(|s| s.split_once('"').unwrap().0)
            .collect::<Vec<_>>();
        assert_eq!(
            titles,
            [
                "unknown&lt;model&gt;: 12 tokens",
                "gpt-6.1-sol: 5 tokens",
                "codex-auto-review: 3 tokens"
            ]
        );
        Ok(())
    })
}
