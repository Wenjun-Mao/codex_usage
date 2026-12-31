use anyhow::Result;
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};
use usage_agent::ApiError;
use usage_dashboard::Dashboard;
use usage_query::Query;

fn setup(path: &Path) -> Result<()> {
    let mut db = usage_ledger::open_writer(path)?;
    let tx = db.transaction()?;
    tx.execute_batch(r#"
        insert into ledger_sources(source_id,source_key,path,session_dir,storage_state,source_device,source_inode,
            size_bytes,mtime_ns,last_seen_at,is_missing,is_stale,stale_reason,error)
        values(1,'k','/a','/','active','dev','ino',100,0,'',0,1,'paginated_history_opening_counter_unavailable','');
        insert into ledger_generations(generation_id,source_id,generation_key,generation_number,status,
            captured_size,captured_mtime_ns,head_sha256,boundary_sha256,record_count,captured_at)
        values(1,1,'g',1,'trusted',100,0,'','',1,'');
        insert into ledger_projects values(1,'unit','Unit <script>','[]','git');
        insert into ledger_contexts values(1,'a',1,'','git','','','','["alias"]');
        insert into ledger_models values(1,'gpt-6.3-astra');
        insert into ledger_tasks values('parent','','root','Retained',1,'','','');
        insert into ledger_usage_events(generation_id,source_record_index,timestamp,timestamp_us,
            task_id,turn_id,model_id,context_id,parent_task_id,usage_role,input_tokens,cached_input_tokens,
            cache_write_input_tokens,output_tokens,reasoning_output_tokens,total_tokens)
        values(1,0,'2026-11-01T05:30:00Z',unixepoch('2026-11-01T05:30:00Z')*1000000,'parent','a',1,1,'','root',1234,923,0,56,9,1290);
    "#)?;
    usage_ledger::advance(&tx)?;
    tx.commit()?;
    Ok(())
}
fn now() -> DateTime<Utc> {
    "2026-11-01T16:00:00Z".parse().unwrap()
}
fn request(d: &mut Dashboard, path: &Path, q: &Query) -> Result<Value> {
    d.report(path, &json!({"timezone":"America/Toronto"}), q, now())
}
fn invitation() -> Query {
    serde_json::from_value(json!({"range":["today"],"allowance_history":["deferred"]})).unwrap()
}
fn status(e: anyhow::Error) -> u16 {
    e.downcast_ref::<ApiError>()
        .unwrap_or_else(|| panic!("{e:?}"))
        .status()
}
fn db_path(t: &tempfile::TempDir) -> PathBuf {
    t.path().join("private/test.db")
}

#[test]
fn compact_report_folds_only_unrequested_details_and_keeps_the_same_actions() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = db_path(&dir);
    setup(&path)?;
    let mut d = Dashboard::default();
    let mut q = invitation();
    let classic = request(&mut d, &path, &q)?;
    q.insert("dashboard_layout".into(), vec!["compact".into()]);
    let folded = request(&mut d, &path, &q)?;
    let html = folded["html"].as_str().unwrap();
    assert!(html.contains(r#"class="comparison-tokens""#));
    assert!(
        !classic["html"]
            .as_str()
            .unwrap()
            .contains(r#"class="comparison-tokens""#)
    );
    let (before, projects) = html
        .split_once(r#"<details class="project-economics-list"><summary>1 project</summary>"#)
        .unwrap();
    assert!(before.contains("Weighted all-project benchmark"));
    assert!(projects.contains("Unit &lt;script&gt;"));
    let (plot, details) = projects
        .split_once(r#"<details class="ub-details"><summary>Details</summary>"#)
        .unwrap();
    assert!(plot.contains("ub-axis-linked"));
    assert!(!plot.contains("Selected range:"));
    for label in [
        "Selected range:",
        "Inspect every hour occurrence",
        "All selected-range project/model values",
        "Selected range totals:",
    ] {
        assert!(details.contains(label), "missing {label}");
    }
    assert_eq!(
        folded["breakdown_navigation"],
        classic["breakdown_navigation"]
    );
    assert_eq!(request(&mut d, &path, &q)?["html"], folded["html"]);
    let actions = folded["breakdown_navigation"]["actions"]
        .as_array()
        .unwrap();
    let hour = actions
        .iter()
        .find(|a| {
            a["state"]["detail"]
                .as_str()
                .is_some_and(|s| s.starts_with("hour:"))
        })
        .unwrap();
    q.insert("breakdown_action".into(), vec![hour.to_string()]);
    let selected = request(&mut d, &path, &q)?;
    let (_, opened) = selected["html"]
        .as_str()
        .unwrap()
        .split_once(r#"<details class="ub-details" open><summary>Details</summary>"#)
        .unwrap();
    assert!(opened.contains("Exact detail"));
    // Reuse in the opposite direction must not fold a legacy client's report.
    assert_eq!(
        request(&mut d, &path, &invitation())?["html"],
        classic["html"]
    );
    Ok(())
}

#[test]
fn chart_annotations_are_opt_in_even_when_switching_layouts() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = db_path(&dir);
    setup(&path)?;
    // The shared November fixture predates the first 6.3 Astra rate.
    usage_ledger::open_writer(&path)?.execute(
        "UPDATE ledger_models SET model_key = 'gpt-6.1-terra' WHERE model_id = 1",
        [],
    )?;
    let mut d = Dashboard::default();
    for (range, marker) in [
        ("7d", "data-cost="),
        ("yesterday", r#"<p class="empty-chart""#),
    ] {
        let mut q = invitation();
        q.insert("range".into(), vec![range.into()]);
        let classic = request(&mut d, &path, &q)?;
        assert!(!classic["html"].as_str().unwrap().contains(marker));
        q.insert("dashboard_layout".into(), vec!["compact".into()]);
        assert!(
            request(&mut d, &path, &q)?["html"]
                .as_str()
                .unwrap()
                .contains(marker)
        );
        q.remove("dashboard_layout");
        assert_eq!(request(&mut d, &path, &q)?["html"], classic["html"]);
    }
    Ok(())
}

#[test]
fn navigation_is_bound_to_the_snapshot_and_explicit_actions() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = db_path(&dir);
    setup(&path)?;
    let mut d = Dashboard::default();
    let mut q = invitation();
    let first = request(&mut d, &path, &q)?;
    let html = first["html"].as_str().unwrap();
    for text in [
        "1,290",
        "gpt-6.3-astra",
        "Unit &lt;script&gt;",
        "Load allowance history",
        "Missing opening history",
        "Observed Output Speed",
        "Project Economics",
        "Agent Activity",
        "Hourly Heatmap",
        "Usage &amp; Allowance Breakdown",
    ] {
        assert!(html.contains(text), "missing {text}");
    }
    assert!(!html.contains("<script>"));
    assert_eq!(first["status"]["coverage"]["history_gap_sources"], 1);
    assert_eq!(first["allowance_navigation"]["deferred"], true);
    let scope = &first["report_scope"];
    assert_eq!(
        scope["day_end"].as_i64().unwrap() - scope["day_start"].as_i64().unwrap(),
        25 * 3600
    );
    let warm = request(&mut d, &path, &q)?;
    assert_eq!(warm["cache_hit"], true);
    assert_eq!(first["html"], warm["html"]);
    let action = first["allowance_navigation"]["actions"][0].to_string();
    q.insert("allowance_action".into(), vec![action.clone()]);
    let opened = request(&mut Dashboard::default(), &path, &q)?;
    assert_ne!(opened["allowance_navigation"]["deferred"], true);
    assert!(
        !opened["html"]
            .as_str()
            .unwrap()
            .contains("Load allowance history")
    );
    q.insert("project_key".into(), vec!["other".into()]);
    assert_eq!(status(request(&mut d, &path, &q).unwrap_err()), 409);
    q.insert("allowance_history".into(), vec!["requested".into()]);
    let filtered = request(&mut d, &path, &q)?;
    assert!(!filtered["html"].as_str().unwrap().contains("1,290"));
    q.remove("project_key");
    let nav = &first["breakdown_navigation"]["actions"];
    let mut a = nav
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["state"]["metric"] == "tokens")
        .unwrap()
        .clone();
    q.insert("breakdown_action".into(), vec![a.to_string()]);
    let selected = request(&mut d, &path, &q)?;
    assert_eq!(
        selected["breakdown_navigation"]["state"]["metric"],
        "tokens"
    );
    a["state"]["detail"] = json!("forged");
    q.insert("breakdown_action".into(), vec![a.to_string()]);
    assert_eq!(status(request(&mut d, &path, &q).unwrap_err()), 400);
    q.remove("breakdown_action");
    let mut db = usage_ledger::open_writer(&path)?;
    let tx = db.transaction()?;
    usage_ledger::advance(&tx)?;
    tx.commit()?;
    drop(db);
    let err = request(&mut d, &path, &q).unwrap_err();
    assert_eq!(
        err.downcast_ref::<ApiError>().unwrap().code(),
        Some("allowance_scope_expired")
    );
    Ok(())
}

#[test]
fn empty_history_is_available_and_standalone_is_read_only() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = db_path(&dir);
    drop(usage_ledger::open_writer(&path)?);
    let mut d = Dashboard::default();
    let before = fs::read(&path)?;
    let report = d.read_only(&path, &json!({}), &invitation(), now())?;
    assert_eq!(report["status"]["last_capture_outcome"], "never");
    assert_eq!(before, fs::read(&path)?);
    let combined = d.shared_allowance(&path, "deferred", None, now())?;
    assert!(combined["reuse"]["until"].is_number());
    let action = combined["navigation"]["actions"][0].to_string();
    let opened = d.shared_allowance(&path, "requested", Some(&action), now())?;
    assert!(opened.get("reuse").is_none());
    assert_ne!(
        opened["navigation"]["scope"],
        combined["navigation"]["scope"]
    );
    Ok(())
}
fn worker(path: &Path, q: &Query, shift: i64) -> Result<Value> {
    Dashboard::default().web_report(
        path,
        &json!({"timezone":"America/Toronto"}),
        q,
        now() + chrono::Duration::seconds(shift),
    )
}

#[test]
fn private_project_labels_separate_worker_caches_but_not_accounting_or_actions() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = db_path(&dir);
    setup(&path)?;
    let db = usage_ledger::open_writer(&path)?;
    db.execute(
        "UPDATE ledger_projects SET project_key='/build/20261220/run_1'",
        [],
    )?;
    drop(db);
    let mut settings = json!({"timezone":"America/Toronto","project_group":{
        "label":"Unit <script>", "heading":"Workspaces",
        "patterns":[["Suite",r"/build/(\d{4})(\d\d)(\d\d)/(\w+)"]]
    }});
    let q = invitation();
    let original = worker(&path, &q, 0)?;
    let mut dash = Dashboard::default();
    let first = dash.web_report(&path, &settings, &q, now())?;
    let html = first["html"].as_str().unwrap();
    assert_eq!(first["cache_hit"], false);
    assert!(html.contains("Suite / 2026-12-20 / run_1"));
    assert!(html.contains("1,290 tokens | 1 run"));
    for key in [
        "breakdown_navigation",
        "report_scope",
        "speed_navigation",
        "allowance_navigation",
    ] {
        assert_eq!(first[key], original[key], "{key}");
    }
    let hit = Dashboard::default().web_report(&path, &settings, &q, now())?;
    assert_eq!(hit["cache_hit"], true);
    assert_eq!(hit["html"], html);
    settings["project_group"]["heading"] = json!("Grouped");
    let changed = dash.web_report(&path, &settings, &q, now())?;
    assert_eq!(changed["cache_hit"], false);
    assert!(
        changed["html"]
            .as_str()
            .unwrap()
            .contains("<span>Grouped</span>")
    );
    let companion = dash.report(&path, &settings, &q, now())?;
    assert!(!companion["html"].as_str().unwrap().contains("Suite /"));
    assert_eq!(worker(&path, &q, 1)?["html"], original["html"]);
    Ok(())
}

#[test]
fn worker_reuses_only_verified_deferred_results() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = db_path(&dir);
    setup(&path)?;
    let mut q = invitation();
    let first = worker(&path, &q, 0)?;
    assert_eq!(first["cache_hit"], false);
    let hit = worker(&path, &q, 1)?;
    assert_eq!(hit["cache_hit"], true);
    let db = usage_ledger::open_writer(&path)?;
    let proof: String = db.query_row(
        "SELECT pricing_revision FROM rendered_reports WHERE cache_key GLOB 'native-prepared:*'",
        [],
        |row| row.get(0),
    )?;
    // Token-selected cost charts were valid under html5, even at this ledger revision.
    assert!(!proof.starts_with("html5:"));
    db.execute(
        "UPDATE rendered_reports SET pricing_revision='html5:' || substr(pricing_revision, 7)
                WHERE cache_key GLOB 'native-prepared:*'",
        [],
    )?;
    let rebuilt = worker(&path, &q, 2)?;
    assert_eq!(rebuilt["cache_hit"], false);
    assert_eq!(rebuilt["ledger_revision"], first["ledger_revision"]);
    assert_eq!(rebuilt["html"], first["html"]);
    assert_eq!(worker(&path, &q, 3)?["cache_hit"], true);
    for key in [
        "html",
        "allowance_navigation",
        "breakdown_navigation",
        "speed_navigation",
        "report_scope",
    ] {
        assert_eq!(first[key], hit[key], "{key}");
    }
    assert_eq!(worker(&path, &q, -1)?["cache_hit"], false);
    assert_eq!(worker(&path, &q, 299)?["cache_hit"], false);
    db.execute("UPDATE rendered_reports SET html=replace(html,'1,290','1,999') WHERE cache_key GLOB 'native-prepared:*'",[])?;
    let repair = worker(&path, &q, 300)?;
    assert_eq!(repair["cache_hit"], false);
    assert_eq!(first["html"], repair["html"]);
    assert_eq!(worker(&path, &q, 301)?["cache_hit"], true);

    db.execute("INSERT INTO capture_runs(request_kind,started_at,completed_at,outcome,ledger_revision,stats_json,error)
        VALUES ('manual','2026-11-01T16:04:00Z','2026-11-01T16:05:00Z','failed',?,'{}','offline')",
        [usage_ledger::revision(&db)?])?;
    let failed = worker(&path, &q, 302)?;
    assert_eq!(failed["cache_hit"], false);
    assert_eq!(failed["ledger_revision"], first["ledger_revision"]);
    assert_eq!(failed["status"]["last_capture_outcome"], "failed");
    assert_eq!(worker(&path, &q, 303)?["cache_hit"], true);

    let action = failed["allowance_navigation"]["actions"][0].to_string();
    q.insert("allowance_action".into(), vec![action]);
    assert_ne!(
        worker(&path, &q, 304)?["allowance_navigation"]["deferred"],
        true
    );
    db.execute(
        "DELETE FROM rendered_reports WHERE cache_key GLOB 'native-allowance-issued:*'",
        [],
    )?;
    assert_eq!(status(worker(&path, &q, 305).unwrap_err()), 400);
    q.remove("allowance_action");
    for index in 0..8 {
        q.insert("project_key".into(), vec![format!("unused-{index}")]);
        worker(&path, &q, 306 + index)?;
    }
    let count: i64 = db.query_row(
        "SELECT count(*) FROM rendered_reports WHERE cache_key GLOB 'native-prepared:*'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(count, 6);
    Ok(())
}

#[test]
fn chart_ignores_cosmetic_theme_but_is_bound_to_the_selection() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = db_path(&dir);
    setup(&path)?;
    let mut q = invitation();
    let first = worker(&path, &q, 0)?;
    q.insert("theme".into(), vec!["night".into()]);
    let night = worker(&path, &q, 1)?;
    assert_ne!(first["html"], night["html"]);
    assert_eq!(night["cache_hit"], false);
    q.insert(
        "breakdown_action".into(),
        vec![first["breakdown_navigation"]["actions"][0].to_string()],
    );
    worker(&path, &q, 2)?;
    q.insert("project_key".into(), vec!["other".to_owned()]);
    assert_eq!(status(worker(&path, &q, 3).unwrap_err()), 409);
    q.remove("project_key");
    q.remove("breakdown_action");
    q.insert(
        "allowance_action".into(),
        vec![first["allowance_navigation"]["actions"][0].to_string()],
    );
    assert_eq!(status(worker(&path, &q, 4).unwrap_err()), 409);
    Ok(())
}
