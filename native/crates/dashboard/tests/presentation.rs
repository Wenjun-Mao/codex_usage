//! Synthetic ledgers only. Follow the actual controls the dashboard published.
use anyhow::{Context, Result};
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use serde_json::{Value, json};
use std::path::Path;
use usage_dashboard::Dashboard;
use usage_query::Query;

fn render(path: &Path, action: Option<&Value>) -> Result<Value> {
    let mut q = Query::from([
        ("range".into(), vec!["today".into()]),
        ("allowance_history".into(), vec!["deferred".into()]),
    ]);
    if let Some(a) = action {
        q.insert("allowance_action".into(), vec![a.to_string()]);
    }
    Dashboard::default().report(
        path,
        &json!({"timezone":"America/Toronto"}),
        &q,
        "2026-11-01T06:45:00Z".parse()?,
    )
}

fn html(response: &Value) -> &str {
    response["html"].as_str().unwrap()
}

fn follow(path: &Path, from: &Value, matches: impl Fn(&Value) -> bool) -> Result<Value> {
    let action = from["allowance_navigation"]["actions"]
        .as_array()
        .context("actions")?
        .iter()
        .find(|a| matches(&a["state"]))
        .context("expected issued action")?;
    assert!(html(from).contains(&usage_view::uri("navigateAllowanceHistory", action)));
    render(path, Some(action))
}

fn captures(report: &Value) -> &str {
    html(report)
        .split_once(r#"<table class="allowance-observations">"#)
        .unwrap()
        .1
        .split_once("</table>")
        .unwrap()
        .0
}

#[test]
fn exact_history_across_clock_fold_and_page_boundary() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("private/test.db");
    let mut db = usage_ledger::open_writer(&path)?;
    let tx = db.transaction()?;
    let first = "2026-11-01T05:00:00.123000Z".parse::<DateTime<Utc>>()?;
    for i in 0..101 {
        let stamp = (first + Duration::minutes(i)).to_rfc3339_opts(SecondsFormat::Micros, false);
        let key = format!("sample-{i}");
        let used = if i == 0 { 1e-5 } else { i as f64 / 20. };
        tx.execute(
            "insert into quota_reads values(?,null,?,'pro',null,'')",
            (i + 1, &stamp),
        )?;
        tx.execute(
            "insert into quota_observations values(?1,?2,?2,1,'codex','secondary',
            'pro',?3,10080,?4,1200,null)",
            (&key, &stamp, used, first.timestamp() + 604800),
        )?;
        tx.execute(
            "insert into quota_provenance values(?,?,'live')",
            (&key, format!("read:{}", i + 1)),
        )?;
    }
    tx.execute("insert into credit_observations values(101,'0',1,1,'')", [])?;
    usage_ledger::advance(&tx)?;
    tx.commit()?;
    drop(db);

    let base = render(&path, None)?;
    let body = html(&base);
    assert!(body.contains(r#"<meter min="0" max="100" value="95.0" aria-label="codex · 7 days percentage remaining" aria-describedby="allowance-observation-0" aria-valuetext="95% remaining">"#));
    assert!(
        body.contains(r#"<time datetime="2026-11-01T06:40:00+00:00">2026-11-01 01:40 EST</time>"#)
    );
    assert!(body.contains("Unlimited credits"));
    assert!(body.contains(r#"title="Exact balance: 0">Unlimited</td>"#));
    assert!(body.contains("Load allowance history"));
    let open = follow(&path, &base, |_| true)?;
    assert!(html(&open).contains("1 reset periods"));
    assert!(!html(&open).contains("Load allowance history"));
    let latest = follow(&path, &open, |s| s["kind"] == "periods" && s["index"] == 0)?;
    let rows = captures(&latest);
    assert!(rows.contains("concurrent tasks may report slightly different values"));
    assert_eq!(rows.matches("<tr><td").count(), 100);
    assert!(rows.contains(r#"title="UTC: 2026-11-01T06:40:00.123000+00:00""#));
    let edt = "01:40:00.123 EDT";
    let est = "01:40:00.123 EST";
    assert!(rows.find(est).unwrap() < rows.find(edt).unwrap());
    assert!(!rows.contains("01:00:00.123 EDT"));

    let older = follow(&path, &latest, |s| s["capture_page"] == 1)?;
    assert_eq!(captures(&older).matches("<tr><td").count(), 1);
    assert!(captures(&older).contains("01:00:00.123 EDT"));
    assert!(captures(&older).contains("<td>1e-05%</td>"));
    let oldest = follow(&path, &older, |s| s["capture_order"] == "oldest")?;
    assert!(html(&oldest).contains("Later captures"));
    assert!(captures(&oldest).contains("01:00:00.123 EDT"));
    assert!(!captures(&oldest).contains(est));
    let tail = follow(&path, &oldest, |s| s["capture_page"] == 1)?;
    assert_eq!(captures(&tail).matches("<tr><td").count(), 1);
    assert!(captures(&tail).contains(est));
    Ok(())
}

#[test]
fn pending_root_indicator_follows_the_project_key_not_the_display_name_or_day() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("private/test.db");
    let mut db = usage_ledger::open_writer(&path)?;
    let tx = db.transaction()?;
    // The root's last verified usage is yesterday in Toronto. Today only
    // its subagent and an unrelated namesake are visible. The namesake
    // has twice the tokens but costs less because all its reads are cached.
    tx.execute_batch(r#"
        insert into ledger_projects values
            (1,'alpha','Studio','[]',''),(2,'beta','Studio','[]','');
        insert into ledger_contexts values
            (1,'alpha',1,'','','','','','[]'),(2,'beta',2,'','','','','','[]');
        insert into ledger_models values(1,'gpt-5.4');
        insert into ledger_tasks values
            ('a','','root','a',1,'','',''),('b','a','subagent','a',1,'','',''),
            ('c','','root','c',2,'','','');
        insert into ledger_sources values
            (1,'s1','one','dir','active','1','1',50,1,'',null,0,1,'stale',''),
            (2,'s2','two','dir','active','1','2',10,1,'',null,0,0,'',''),
            (3,'s3','three','dir','active','1','3',10,1,'',null,0,0,'','');
        insert into ledger_generations
            select source_id,source_id,source_key,1,'trusted',10,1,'','',1,'','' from ledger_sources;
        with rows(id,task,parent,role,project,stamp,input,cached) as (values
            (1,'a','','root',1,'2026-11-01T02:30:00Z',1500,0),
            (2,'b','a','subagent',1,'2026-11-01T05:30:00Z',1500,0),
            (3,'c','','root',2,'2026-11-01T06:31:00Z',3000,3000))
        insert into ledger_usage_events
            select id,id,0,stamp,unixepoch(stamp)*1000000,task,'turn',1,project,parent,role,
                input,cached,0,0,0,input from rows;
    "#)?;
    usage_ledger::advance(&tx)?;
    tx.commit()?;
    let result = render(&path, None)?;
    let report = html(&result);
    assert!(report.contains("Last verified entries in pending files: Studio (2026-10-31)"));
    let (_, breakdown) = report
        .split_once(r#"data-report-section="project-breakdown""#)
        .unwrap();
    // The two 01:00 hours have opposite missing roles. Tooltips and
    // accessible descriptions must both distinguish missing from zero.
    for label in ["Root tasks", "Subagents"] {
        let none = format!("{label}: No verified usage");
        assert!(
            report.contains(&format!("<span>{none}</span>")),
            "unqualified role tooltip: {label}"
        );
        assert!(!report.contains(&format!("{label}: No usage")));
    }
    assert!(report.contains(r#"aria-description="Root tasks: No verified usage; Subagents: $"#));
    assert!(report.contains("3,000 tokens; Subagents: No verified usage"));
    for (unit, position) in [("cost", 0), ("tokens", 1)] {
        let (_, chart) = breakdown
            .split_once(&format!("data-comparison-metric=\"{unit}\""))
            .unwrap();
        let matrix = chart.split_once("class=\"model-legend\"").unwrap().0;
        let rows = matrix
            .split("data-project-key=\"")
            .skip(1)
            .collect::<Vec<_>>();
        assert_eq!(rows.len(), 2);
        assert!(rows[position].starts_with("alpha\""));
        assert!(
            rows[position].contains("History pending") && rows[position].contains("2026-10-31")
        );
        assert!(rows[position].contains("Studio Root tasks, no verified usage"));
        assert!(rows[1 - position].starts_with("beta\""));
        assert!(
            !rows[1 - position].contains("History pending"),
            "other project marked pending"
        );
    }
    let tx = db.transaction()?;
    tx.execute_batch(
        "update ledger_generations set captured_size=50 where source_id=1;
                      update ledger_sources set is_stale=0, stale_reason='' where source_id=1;",
    )?;
    usage_ledger::advance(&tx)?;
    tx.commit()?;
    let complete = render(&path, None)?;
    assert!(!html(&complete).contains("History pending"));
    assert!(html(&complete).contains(r#"aria-description="Root tasks: No usage; Subagents: $"#));
    assert!(html(&complete).contains("3,000 tokens; Subagents: No usage"));
    assert!(!html(&complete).contains("Root tasks: No verified usage"));
    Ok(())
}

#[test]
fn tiny_costs_keep_distinct_labels_and_accessible_comparisons() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("private/test.db");
    let mut db = usage_ledger::open_writer(&path)?;
    let tx = db.transaction()?;
    tx.execute_batch(r#"
        insert into ledger_sources values(1,'s','test','dir','active','1','2',10,1,'',null,0,0,'','');
        insert into ledger_generations values(1,1,'g',1,'trusted',10,1,'','',3,'','');
        insert into ledger_projects values
            (1,'tiny','Tiny & Co','[]',''),(2,'micro','Micro','[]','');
        insert into ledger_contexts values
            (1,'tiny',1,'','','','','','[]'),(2,'micro',2,'','','','','','[]');
        insert into ledger_models values(1,'gpt-5.4'),(2,'unknown <future>');
        insert into ledger_tasks values
            ('t','','root','t',1,'','',''),('m','','root','m',2,'','','');
        with rows(id,project,model,cached) as (values(1,1,1,0),(2,2,1,1),(3,2,2,0))
        insert into ledger_usage_events
            select id,1,id,'2026-11-01T05:30:00+00:00',unixepoch('2026-11-01T05:30:00Z')*1000000,
                case project when 1 then 't' else 'm' end,'turn'||id,model,project,'','root',
                1,cached,0,0,0,1 from rows;
    "#)?;
    usage_ledger::advance(&tx)?;
    tx.commit()?;
    drop(db);
    let base = render(&path, None)?;
    let report = html(&base);
    for text in [
        "1 tokens | $0.000002 / turn | 1 turns",
        "2 tokens | $0.0000002 / turn | 2 turns",
        "Exact: $2.5e-7",
        r#"aria-label="Average API-equivalent cost per response" title="Average API-equivalent cost per response">Cost / resp."#,
        r#"aria-label="Average API-equivalent cost per turn" title="Average API-equivalent cost per turn">Cost / turn"#,
        r#"aria-label="Tiny &amp; Co Subagents, no usage""#,
        r#"data-role-label="Root tasks"><div class="project-role-metric">"#,
        r#"class="chart-scroll tooltip-chart-scroll"><div data-comparison-metric="cost">"#,
        "0.0 credits",
        "unknown &lt;future&gt;",
        r#"aria-label="No published rate""#,
        "Cached, regular, and reported cache-write input add to Input.",
    ] {
        assert!(report.contains(text), "missing {text}");
    }
    // One uncached token costs more than Micro's cached + unpriced pair.
    let (cost, tokens) = report
        .split_once(r#"<div data-comparison-metric="tokens">"#)
        .unwrap();
    for (chart, first, second) in [(cost, "tiny", "micro"), (tokens, "micro", "tiny")] {
        let matrix = chart
            .split_once(r#"class="project-breakdown-matrix""#)
            .unwrap()
            .1;
        let projects: Vec<_> = matrix
            .split(r#"data-project-key=""#)
            .skip(1)
            .map(|part| part.split_once('"').unwrap().0)
            .collect();
        assert_eq!(projects, [first, second]);
    }
    let open = follow(&path, &base, |_| true)?;
    assert!(html(&open).contains("0 observed periods"));
    assert!(html(&open).contains(r#"aria-label="Allowance period history"></ol>"#));
    assert!(!html(&open).contains(r#"<table class="allowance-reset-periods">"#));
    Ok(())
}

#[test]
fn coverage_stays_with_totals_even_if_no_project_can_be_shown() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("private/test.db");
    let db = usage_ledger::open_writer(&path)?;
    let mut dashboard = Dashboard::default();
    let mut report = || {
        dashboard.report(
            &path,
            &json!({"timezone":"America/Toronto"}),
            &Query::new(),
            "2026-11-01T06:45:00Z".parse().unwrap(),
        )
    };
    let before = report()?;
    let indicator = r#"class="capture-coverage" role="status""#;
    assert!(!html(&before).contains(indicator));
    db.execute("insert into ledger_sources values(1,'s','private/path','dir','active','1','2',10,1,'',null,0,0,'','')", [])?;
    for _ in 0..2 {
        let pending = report()?;
        assert_eq!(before["ledger_revision"], pending["ledger_revision"]);
        let (overview, _) = html(&pending).split_once("class=\"kpi\"").unwrap();
        assert!(overview.contains(indicator) && overview.contains("1 file pending"));
        assert!(html(&pending).contains("No verified usage in this selection."));
        assert!(!html(&pending).contains("private/path"));
    }
    // A source without a trusted generation can be empty, with no byte backlog.
    db.execute("update ledger_sources set size_bytes=0", [])?;
    let unknown = report()?;
    assert_eq!(unknown["status"]["coverage"]["complete"], false);
    assert!(html(&unknown).contains(indicator));
    assert!(html(&unknown).contains("No verified usage in this selection."));
    assert!(!html(&unknown).contains("1 file pending"));

    db.execute("delete from ledger_sources", [])?;
    let clean = report()?;
    assert_eq!(before["ledger_revision"], clean["ledger_revision"]);
    assert!(!html(&clean).contains(indicator));
    db.execute("insert into capture_runs(request_kind,started_at,completed_at,outcome,ledger_revision,stats_json,error)
        values ('manual','2026-11-01T06:42:00Z','2026-11-01T06:43:00Z','failed',?,'{}','private/error')",
        [usage_ledger::revision(&db)?])?;
    let failed = report()?;
    assert_eq!(failed["status"]["coverage"]["complete"], true);
    let (overview, _) = html(&failed).split_once("class=\"kpi\"").unwrap();
    assert!(
        overview.contains(indicator) && overview.contains("Latest capture did not finish"),
        "lost capture warning beside totals"
    );
    assert!(!html(&failed).contains("private/error"));
    Ok(())
}
