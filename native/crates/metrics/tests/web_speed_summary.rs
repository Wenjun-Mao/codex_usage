mod common;

use anyhow::Result;
use common::{database, filter, sha};
use serde_json::json;
use usage_metrics::SpeedSnapshot;
use usage_query::{Query, parse_date};

const MODELS: [&str; 2] = ["Test <script>", "gpt-6.2-sol"];

fn summary(html: &str) -> &str {
    html.split_once(r#"<div class="speed-range-summary">"#)
        .unwrap()
        .1
        .split_once("</div>")
        .unwrap()
        .0
}

#[test]
fn frozen_machine_summary_survives_hourly_paging_and_empty_windows() -> Result<()> {
    let (db, _root) = database()?;
    let f = filter()?;
    let state = SpeedSnapshot::read(&db, &f, &Query::new(), parse_date("2026-11-03")?)?;
    drop(db);
    let daily = state.navigate_web(&Query::new(), MODELS)?;
    let extension = state.report()?;
    assert_eq!(extension.summaries, daily.summaries);
    assert_eq!(extension.navigation, daily.navigation);
    assert!(!extension.html.contains("speed-range-summary"));
    assert!(extension.html.contains("Account-wide timing history:"));
    assert!(
        daily
            .html
            .contains("Selected machine view timing coverage: 2 sources checked")
    );
    assert!(!daily.html.contains("Account-wide timing history:"));
    assert!(!daily.html.contains("<script>"));
    let selected = summary(&daily.html);
    assert!(selected.contains("42 eligible responses"));
    assert!(selected.contains("297.8 tok/s"));
    assert!(selected.contains("5 eligible responses"));
    assert!(selected.contains("Small sample"));
    assert!(selected.contains("Test &lt;script&gt;"));

    // Private 3.1.4 rc-77d46035 render_speed: fixture.sql, 30d in Toronto
    // on Nov 3, both usage model keys, and filter().scope. Entire sections.
    assert_eq!(
        sha(&daily.html),
        "b1cbf0b58c70e4a0bdc0ec202de62b51fd8ed56746f83c4af004765a91d5a87c"
    );
    for (window, digest) in [
        (
            "2026-10-28",
            "8b1389d31f8fb2b4ec282fabe2f415f7957c587bd6a03643142e10c97e7adfff",
        ),
        (
            "2026-10-12",
            "17efd115395656d69cf2c6a754a9209be6d71e45e1ec502dc2a986fffed06967",
        ),
    ] {
        let q = serde_json::from_value(json!({
            "speed_granularity":["hourly"], "speed_window_start":[window], "speed_window_scope":[f.scope]
        }))?;
        let page = state.navigate_web(&q, MODELS)?;
        assert_eq!(page.navigation, state.navigate(&q)?.navigation);
        assert_eq!(summary(&page.html), selected);
        assert_eq!(sha(&page.html), digest);
    }
    Ok(())
}

#[test]
fn one_to_four_eligible_responses_do_not_become_a_median() -> Result<()> {
    // Borrow the tuple so its connection drops before its temporary directory.
    let (db, _) = &database()?;
    db.execute("UPDATE ledger_speed_facts SET reason='excluded' WHERE record_index NOT IN (101,501,502,503,504)", [])?;
    let q = Query::new();
    let state = SpeedSnapshot::read(db, &filter()?, &q, parse_date("2026-11-03")?)?;
    let report = state.navigate_web(&q, MODELS)?;
    let selected = summary(&report.html);
    assert!(selected.contains("1 eligible response \u{b7} median requires five"));
    assert!(selected.contains("4 eligible responses \u{b7} median requires five"));
    assert!(
        report
            .html
            .contains("five eligible responses in the same day")
    );
    assert!(!report.html.contains("speed-detail-"));
    assert!(report.summary(MODELS[0]).contains("Unavailable"));
    assert_eq!(
        sha(&report.html),
        "94f206531f2ed50c677db2813f3bc4c7d911b33c60c2eb3fe8fe81db77176c68"
    );
    Ok(())
}

#[test]
fn project_filter_and_untimed_usage_do_not_add_chart_series() -> Result<()> {
    let (db, _) = &database()?;
    let projects = ["b".to_owned()];
    let mut f = filter()?;
    f.projects = &projects;
    let q = Query::new();
    let read = || SpeedSnapshot::read(db, &f, &q, parse_date("2026-11-03")?);
    let scoped = read()?.navigate_web(&q, [MODELS[0]])?;
    assert!(summary(&scoped.html).contains("5 eligible responses"));
    assert!(!scoped.html.contains("gpt-6.2-sol"));
    db.execute("DELETE FROM ledger_speed_facts WHERE generation_id=2", [])?;
    let state = read()?;
    let untimed = state.navigate_web(&q, [MODELS[0], MODELS[0]])?;
    assert_eq!(untimed.html.matches("Test &lt;script&gt;").count(), 1);
    assert!(summary(&untimed.html).contains("No eligible timing"));
    assert!(untimed.summaries.is_empty());
    assert!(untimed.html.contains(r#"<div class="speed-legend"></div>"#));
    let blank = state.navigate_web(&q, [])?;
    assert!(summary(&blank.html).contains("No eligible timing in the selected range."));
    assert!(!summary(&blank.html).contains("<ul>"));
    Ok(())
}
