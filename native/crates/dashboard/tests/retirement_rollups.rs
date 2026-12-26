//! Price retained events at their own timestamps, including a single missing
//! quote among identically named models. Check both selected facts and HTML.
use anyhow::{Context, Result};
use chrono::{DateTime, Duration, Utc};
use rusqlite::params;
use serde_json::json;
use usage_dashboard::Dashboard;
use usage_query::{Query, Selection, Usage, summarize};

fn report(rows: &[(&str, DateTime<Utc>)]) -> Result<(Usage, String)> {
    let rows: Vec<_> = rows
        .iter()
        .map(|&(model, stamp)| (model, stamp, [1000, 0, 0, 100]))
        .collect();
    detailed(&rows)
}

fn detailed(rows: &[(&str, DateTime<Utc>, [i64; 4])]) -> Result<(Usage, String)> {
    detailed_as(rows, "root")
}

fn detailed_as(rows: &[(&str, DateTime<Utc>, [i64; 4])], role: &str) -> Result<(Usage, String)> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("private/test.db");
    let mut db = usage_ledger::open_writer(&path)?;
    let tx = db.transaction()?;
    tx.execute_batch("
        insert into ledger_sources values(1,'s','test','dir','active','1','2',10,1,'',null,0,0,'','');
        insert into ledger_generations values(1,1,'g',1,'trusted',10,1,'','',0,'','');
        insert into ledger_projects values(1,'project','Project','[]','');
        insert into ledger_contexts values(1,'ctx',1,'','','','','','[]');
    ")?;
    for (n, (model, stamp, [input, read, write, output])) in rows.iter().enumerate() {
        let id = i64::try_from(n + 1)?;
        let task = format!("session-{id}");
        tx.execute(
            "insert into ledger_tasks values(?1,'',?2,?1,1,'','','')",
            (task.as_str(), role),
        )?;
        tx.execute(
            "insert into ledger_models(model_key) select ?1 where not exists
            (select 1 from ledger_models where model_key=?1)",
            [model],
        )?;
        tx.execute(
            "insert into ledger_usage_events
            select ?1,1,?1,?2,?3,?4,'turn',model_id,1,'',?10,?6,?7,?8,?9,0,?6+?9
            from ledger_models where model_key=?5",
            params![
                id,
                stamp.to_rfc3339(),
                stamp.timestamp_micros(),
                task,
                model,
                input,
                read,
                write,
                output,
                role
            ],
        )?;
    }
    tx.execute(
        "update ledger_generations set record_count=?1",
        [i64::try_from(rows.len())?],
    )?;
    usage_ledger::advance(&tx)?;
    tx.commit()?;

    let settings = json!({"timezone":"UTC"});
    let query = Query::from([("range".into(), vec!["all".into()])]);
    let now = "2026-12-12T12:00:00Z".parse()?;
    let s = Selection::parse(&query, &settings, now)?;
    let read = db.transaction()?;
    let usage = summarize(&read, &s, &usage_account::price_book(&read)?)?;
    read.commit()?;
    drop(db);
    let response = Dashboard::default().report(&path, &settings, &query, now)?;
    let html = response["html"].as_str().context("report HTML")?;
    Ok((usage, html.to_string()))
}

fn verify(data: &Usage, html: &str, expected: &[(&str, f64, f64)]) {
    // Only the first model also has a pre-launch event.
    assert_eq!(data.all.models.len(), expected.len());
    let total = &data.all.total;
    assert_eq!(total.total(), (expected.len() as i64 + 1) * 1100);
    assert_eq!(
        (total.unknown_usd, total.unknown_credits, total.excluded),
        (1100, 1100, 0)
    );
    for (n, &(key, dollars, credits)) in expected.iter().enumerate() {
        let model = &data.all.models[key].total;
        let missing = if n == 0 { 1100 } else { 0 };
        assert_eq!(model.total(), 1100 + missing);
        assert_eq!(
            (model.unpriced(), model.unknown_credits),
            (missing, missing)
        );
        assert!((model.usd - dollars).abs() < 1e-12, "{key}");
        assert!((model.credits - credits).abs() < 1e-12, "{key}");
        let start = format!(r#"<tr class="model-summary-row"><th scope="row">{key}</th>"#);
        let row = html
            .split_once(&start)
            .unwrap()
            .1
            .split_once("</tr>")
            .unwrap()
            .0;
        assert_eq!(
            row.matches(r#"class="model-partial">partial"#).count(),
            if n == 0 { 2 } else { 0 }
        );
    }
    for message in [
        "API USD excludes 1,100 tokens",
        "No price data is available for 1,100 tokens",
        "1,100 without credit rates",
        "Pricing table as of 2026-12-11",
    ] {
        assert!(html.contains(message), "{message}");
    }
}

#[test]
fn launch_day_partial_rows_explain_unpriced_events() -> Result<()> {
    for (date, key, usd, credits) in [
        ("2026-09-22", "gpt-6-sol", 0.003, 0.075),
        ("2026-09-29", "gpt-6.1-sol", 0.003, 0.075),
        ("2026-10-26", "gpt-6.1-terra", 0.0015, 0.0375),
    ] {
        let launch = format!("{date}T00:00:00Z").parse::<DateTime<Utc>>()?;
        let (data, html) = report(&[(key, launch - Duration::microseconds(1)), (key, launch)])?;
        verify(&data, &html, &[(key, usd, credits)]);
    }
    Ok(())
}

#[test]
fn older_models_and_new_siblings_keep_separate_usage_and_prices() -> Result<()> {
    let at = "2026-11-17T00:00:00Z".parse::<DateTime<Utc>>()?;
    let (data, html) = report(&[
        ("gpt-6.2-astra", at - Duration::seconds(1)),
        ("gpt-6.2-astra", at),
        ("gpt-6.2-sol", at),
        ("gpt-6-astra", at),
        ("gpt-6.1-sol", at),
    ])?;
    verify(
        &data,
        &html,
        &[
            ("gpt-6.2-astra", 0.012, 0.3),
            ("gpt-6.2-sol", 0.003, 0.075),
            ("gpt-6-astra", 0.015, 0.375),
            ("gpt-6.1-sol", 0.003, 0.075),
        ],
    );

    let at = "2026-12-11T00:00:00Z".parse::<DateTime<Utc>>()?;
    let before = at - Duration::microseconds(1);
    let (data, html) = report(&[
        ("gpt-6.3-astra", before),
        ("gpt-6.3-astra", at),
        ("gpt-6.2-astra", before),
    ])?;
    verify(
        &data,
        &html,
        &[("gpt-6.3-astra", 0.012, 0.3), ("gpt-6.2-astra", 0.012, 0.3)],
    );
    Ok(())
}

fn section<'a>(html: &'a str, name: &str) -> &'a str {
    let tag = format!(r#"data-report-section="{name}-details""#);
    html.split_once(&tag)
        .unwrap()
        .1
        .split_once("</section>")
        .unwrap()
        .0
}

#[test]
fn model_categories_conserve_valuations_across_dates_and_tiers() -> Result<()> {
    let launch = "2026-09-22T00:00:00Z".parse::<DateTime<Utc>>()?;
    let short = [272_000, 70_000, 20_000, 30_000];
    let long = [272_001, 71_000, 21_000, 31_000];
    let (data, html) = detailed(&[
        ("gpt-6-sol", launch - Duration::microseconds(1), short),
        ("gpt-6-sol", launch, short),
        ("gpt-6-sol", launch + Duration::days(1), long),
    ])?;
    let t = &data.all.models["gpt-6-sol"].total;
    assert_eq!((t.unpriced(), t.unknown_credits), (302_000, 302_000));
    assert_eq!(t.unknown_usd_parts, [182_000, 70_000, 20_000, 30_000]);
    assert_eq!(t.unknown_credit_parts, t.unknown_usd_parts);
    assert!((t.usd_parts[2] - 0.155).abs() < 1e-12);
    assert!((t.credit_parts[2] - 2.05).abs() < 1e-12);
    assert!((t.usd - t.usd_parts.iter().sum::<f64>()).abs() < 1e-12);
    assert!((t.credits - t.credit_parts.iter().sum::<f64>()).abs() < 1e-12);
    let rows = usage_query::categories(t);
    for key in ["api_unpriced_tokens", "credit_unpriced_tokens"] {
        assert_eq!(rows[1][key], 272_000);
    }
    for key in ["api_cost_usd", "estimated_standard_credits"] {
        let amounts: Vec<_> = rows.iter().map(|r| r[key].as_f64().unwrap()).collect();
        assert!((amounts[1] - amounts[2..5].iter().sum::<f64>()).abs() < 1e-12);
        assert!((amounts[0] - amounts[1] - amounts[5]).abs() < 1e-12);
    }
    let model = section(&html, "model");
    for part in [model, section(&html, "hourly")] {
        assert!(!part.contains("Share") && !part.contains(r#"class="bar""#));
    }
    assert_eq!(
        model
            .matches(r#"<details class="model-breakdown">"#)
            .count(),
        1
    );
    for label in ["Input subtotal", "Regular input", "Cache write (reported)"] {
        assert!(model.contains(&format!("scope=\"row\">{label}")));
    }
    for text in [
        r#"aria-labelledby="model-details-heading""#,
        r#"aria-label="Token and price categories for gpt-6-sol""#,
        "ordinary input contribution, not a separate surcharge",
        "Fast usage cannot be identified",
    ] {
        assert!(model.contains(text), "{text}");
    }
    assert!(model.contains(&format!(
        r#"{:.2} <span class="model-partial">partial</span></td>"#,
        t.credits
    )));
    assert!(!model.contains(&format!("{:.6}</td>", t.credits)));
    Ok(())
}

#[test]
fn missing_prices_are_not_displayed_as_known_or_rounded_zero() -> Result<()> {
    let at = "2026-09-22T00:00:00Z".parse::<DateTime<Utc>>()?;
    let (_, html) = detailed(&[("future-model", at, [100, 20, 10, 5])])?;
    let model = section(&html, "model");
    let dash = r#"<span aria-label="No published rate">&mdash;</span>"#;
    assert_eq!(model.matches(dash).count(), 14);
    assert!(model.contains("No Credit Rate</th>") && model.contains("105</td>"));

    let (data, html) = detailed(&[("gpt-6-sol", at, [20, 0, 0, 0])])?;
    assert_eq!(data.all.total.credits, 0.001);
    let model = section(&html, "model");
    assert!(model.contains("&lt;0.01</td>"));
    assert!(!model.contains(dash));
    Ok(())
}

#[test]
fn subscription_review_credits_are_zero_only_from_the_announced_instant() -> Result<()> {
    let at = "2026-10-06T03:14:00-04:00".parse::<DateTime<Utc>>()?;
    let tokens = [1_000_000, 700_000, 100_000, 10_000];
    let expected = [1_000_000, 700_000, 100_000, 10_000, 0, 1_010_000];
    let key = "codex-auto-review";
    for (role, label, slot) in [("root", "Root", 0), ("subagent", "Subagent", 1)] {
        for when in [at, at + Duration::days(1)] {
            let (data, html) = detailed_as(&[(key, when, tokens)], role)?;
            let total = &data.all.total;
            assert_eq!(total.responses, 1);
            assert_eq!(total.tokens, expected);
            assert_eq!((total.unpriced(), total.excluded), (1_010_000, 1_010_000));
            assert_eq!((total.credits, total.unknown_credits), (0., 0));
            assert_eq!(total.credit_parts, [0.; 4]);
            assert_eq!(total.uncached_credits, 0.);
            assert_eq!(data.all.roles[1 - slot].responses, 0);
            let by_role = &data.all.models[key].roles[slot];
            assert_eq!(by_role.tokens, total.tokens);
            assert_eq!(data.agent_roles[label].total(), 1_010_000);
            assert_eq!(by_role.uncached_credits, 0.);
            let categories = usage_query::categories(by_role);
            assert_eq!(categories[1]["category"], "Input subtotal");
            assert_eq!(categories[1]["estimated_standard_credits"], 0.);
            assert!(section(&html, "model").contains(">0.00</td>"));
        }
    }
    let db = rusqlite::Connection::open_in_memory()?;
    db.execute_batch(
        "create table ledger_models(model_id integer primary key,model_key text);
        insert into ledger_models values(1,'codex-auto-review'),(2,' CODEX-AUTO-REVIEW '),
        (3,'unknown'),(4,'gpt-6.1-sol-review'),(5,'codex-auto-review-v2'),
        (6,'codex-auto-review-pro'),(7,'openai.codex-auto-review')",
    )?;
    let prices = usage_account::price_book(&db)?;
    for id in 1..=7 {
        for time in [at.timestamp_micros() - 1, at.timestamp_micros(), i64::MAX] {
            let q = prices.model(id)?.quote(expected, time);
            let included = id <= 2 && time >= at.timestamp_micros();
            assert_eq!(q.usd, None);
            assert_eq!(q.excluded, included);
            assert_eq!(q.credits, included.then_some(0.));
            assert_eq!(q.credit_parts, [0.; 4]);
            if included {
                let value = usage_query::Totals::response(expected, q)?;
                assert_eq!(value.uncached_credits, 0.);
                assert_eq!(value.unknown_credits, 0);
            }
        }
    }
    Ok(())
}

#[test]
fn summary_and_token_tables_use_the_same_credit_precision() -> Result<()> {
    let at = "2026-12-01T12:00:00Z".parse::<DateTime<Utc>>()?;
    // Four cached Sol tokens land one binary64 step below 0.00001;
    // forty cached Luna tokens hit that display threshold exactly.
    for (key, n, want) in [
        ("codex-auto-review", 20, "0.0"),
        ("gpt-6.2-sol", 16_000, "0.04"),
        ("gpt-6.2-sol", 4, "0.000010"),
        ("gpt-6-luna", 40, "0.00001"),
        ("gpt-6.2-sol", 407_033, "1.0"),
        ("gpt-6.2-sol", 7_112_980_000, "17,782"),
    ] {
        let (data, html) = detailed(&[(key, at, [n, n, 0, 0])])?;
        let (_, kpi) = html
            .split_once(r#"Codex Credits</div><strong class="kpi-value">"#)
            .context("credits KPI")?;
        assert_eq!(
            kpi.split_once("</strong>").unwrap().0,
            want,
            "{key}: {n} {:?}",
            data.all.total.credits
        );
        for table in ["daily", "hourly", "project"] {
            let body = section(&html, table);
            assert!(
                body.contains(&format!(r#"<td class="num">{want}</td>"#)),
                "{key}: {n} {table}"
            );
        }
    }
    Ok(())
}
