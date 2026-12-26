mod chart_replacement_ledger;
use anyhow::Result;
use chart_replacement_ledger::{Ledger, between, contains, event, range};
use serde_json::json;
use usage_account::{Engine, Snapshot};
use usage_query::{Selection, Totals, Usage};

fn meter(used: f64, plan: &str) -> Result<Ledger> {
    Ledger::new(&[event("gpt-6-sol", 100)], |db| {
        let stamp = "2026-10-09T12:00:00+00:00";
        db.execute(
            "insert into quota_reads values(1,null,?,?,null,'')",
            [stamp, plan],
        )?;
        db.execute("insert into quota_observations values('capture:1',?1,?1,1,'codex','primary',?2,?3,10080,unixepoch('2026-10-16T12:00:00Z'),null,null)",
            rusqlite::params![stamp,plan,used])?;
        db.execute(
            "insert into quota_provenance values('capture:1','read:1','live')",
            [],
        )?;
        Ok(())
    })
}

fn panel(html: &str) -> &str {
    between(
        html,
        r#"<section class="section usage-breakdown""#,
        "</section>",
    )
}

#[test]
fn meter_labels_reserve_endpoints_for_actual_saturation() -> Result<()> {
    for (used, label, left) in [
        (0., "0", "100"),
        (100., "100", "0"),
        (99.99999, "&gt;99.99", "&lt;0.01"),
        (0.00001, "&lt;0.01", "&gt;99.99"),
        (12.345, "12.34", "87.66"),
        (87.655, "87.66", "12.34"),
        (50., "50", "50"),
    ] {
        let page = meter(used, "pro")?.report(&range("today"))?;
        let html = page["html"].as_str().unwrap();
        let summary = between(html, r#"<span class="allowance-bucket-usage">"#, "</span>");
        assert_eq!(summary, format!("{label}% used \u{b7} {left}% remaining"));
        assert!(html.contains(&format!(r#"aria-valuetext="{left}% remaining""#)));

        // The weekly chart formats remaining percentages independently of the meter.
        let chart = panel(html);
        let mark = between(chart, r#"<circle class="ub-account-point""#, "</circle>");
        let key = between(
            chart,
            r#"<div class="ub-legend ub-meter-legend">"#,
            "</div>",
        );
        let reading = format!("{left}% weekly allowance remaining&#10;");
        assert!(mark.contains(&format!(r#"aria-label="{reading}"#)));
        assert!(mark.contains(&format!("<title>{reading}")));
        assert!(key.contains(&format!("Latest capture in selected range&#10;{reading}")));
        assert_eq!(between(key, ">", "</span>"), format!("Latest: {left}%"));
    }
    Ok(())
}

#[test]
fn overlay_escapes_untrusted_plan_text_in_marks_and_key() -> Result<()> {
    let page = meter(0., r#"<script>""#)?.report(&range("today"))?;
    let chart = panel(page["html"].as_str().unwrap());
    assert!(!chart.contains("<script>"));
    for part in [
        between(chart, "<circle ", "</circle>"),
        between(chart, "ub-meter-legend", "</div>"),
    ] {
        assert!(part.contains("&lt;script&gt;&quot;"));
    }
    Ok(())
}

#[test]
fn detail_rounding_leaves_the_supplied_valuation_intact() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut db = usage_ledger::open_writer(&dir.path().join("private/test.db"))?;
    let tx = db.transaction()?;
    let now = "2026-10-09T12:00:00Z".parse()?;
    let selection = Selection::parse(&range("today"), &json!({"timezone":"UTC"}), now)?;
    let mut data = Usage::default();
    let g = data.projects.entry("demo".into()).or_default();
    g.label = "Demo".into();
    g.models.entry("astra".into()).or_default().total = Totals {
        tokens: [1234567, 0, 0, 0, 0, 1234567],
        responses: 1,
        usd: 74.19778399999994,
        credits: 0.04,
        unknown_usd: 1,
        excluded: 2,
        unknown_credits: 3,
        ..Totals::default()
    };
    let row = || &data.projects["demo"].models["astra"].total;
    let original = serde_json::to_value(row())?;
    let snapshot = Snapshot {
        connection: &tx,
        file_id: "synthetic",
        revision: usage_ledger::revision(&tx)?,
        now: now.timestamp(),
        complete: true,
    };
    let (html, _) = Engine::default().visit(snapshot, |account| {
        usage_chart::render(
            &tx,
            &selection,
            &data,
            account,
            usage_chart::Presentation {
                complete: true,
                compact: false,
            },
            "test",
            None,
        )
    })?;
    let table = between(&html, "All selected-range project/model values", "</table>");
    contains(
        table,
        &[
            "1,234,567",
            "$74.20 + unknown (1 tokens); API-excluded review tokens 2",
            "0.04 + unknown (3 tokens)",
        ],
    );
    assert!(!html.contains("74.19778399999994"));
    assert_eq!(serde_json::to_value(row())?, original);
    Ok(())
}
