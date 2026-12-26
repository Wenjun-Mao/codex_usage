mod chart_replacement_ledger;
use anyhow::Result;
use chart_replacement_ledger::{Event, Ledger, between, contains, event, range};
use usage_view::adaptive_usd;

fn report(rows: &[Event]) -> Result<String> {
    Ok(
        Ledger::new(rows, |_| Ok(()))?.report(&range("all"))?["html"]
            .as_str()
            .unwrap()
            .to_owned(),
    )
}

fn primary(html: &str) -> &str {
    between(
        html,
        r#"<table class="project-economics-models""#,
        "</table>",
    )
}

#[test]
fn model_turn_prices_and_reported_writes_are_accessible_without_scripts() -> Result<()> {
    let rows = [
        ("alpha", "alpha-turn", "gpt-5.6-sol", 100, 30),
        ("alpha", "alpha-turn", "gpt-5.6-terra", 50, 10),
        ("beta", "beta-turn", "gpt-5.6-sol", 40, 0),
        ("beta", "", "unknown-model", 20, 0),
    ]
    .map(|(project, turn, model, n, write)| Event {
        project,
        turn,
        write,
        cached: n / 2,
        output: n / 10,
        stamp: "2026-09-10T00:00:00Z",
        ..event(model, n)
    });
    let html = report(&rows)?;
    contains(
        &html,
        &[
            r#"data-report-section="project-economics" aria-labelledby="project-economics-heading""#,
            "Weighted all-project benchmark",
            "Ledger only",
            "Response cost averages use fully priced responses; turn cost averages use fully priced turns.",
            "Small sample",
            r#"<details class="project-economics-project">"#,
            "Per-model comparison for alpha",
            "Per-model comparison for beta",
            "Totals, shares, coverage and priceability",
            "Response coverage",
            "Token coverage",
            "Average cost / turn",
            "Priceable turns only",
            r#"<details class="token-accounting"><summary>Token Accounting</summary>"#,
            "Cache Write (reported) is taken from the selected ledger exactly as Codex reported it",
            r#"<th class="num">Cache Write (reported)</th>"#,
        ],
    );
    contains(
        primary(&html),
        &[
            r#"<th scope="col">Model</th>"#,
            r#"<th scope="row">gpt-5.6-sol</th>"#,
            r#"aria-label="Average API-equivalent cost per response""#,
            "Cost / resp.",
            r#"aria-label="Average API-equivalent cost per turn""#,
            "Cost / turn",
            "Responses / turn",
            "Tokens / turn",
            "Measured turns",
        ],
    );
    let project = between(
        &html,
        r#"data-report-section="project-details""#,
        "</section>",
    );
    assert!(between(project, "<tr><td>alpha</td>", "</tr>").contains(r#"<td class="num">40</td>"#));
    for banned in ["fetch(", "XMLHttpRequest", "<script"] {
        assert!(!html.contains(banned));
    }
    Ok(())
}

#[test]
fn comparison_hides_binary_noise_but_discloses_both_exact_means() -> Result<()> {
    // Each response costs $0.10: 25k at $4/M or 50k at $2/M.
    let html = report(&[
        event("gpt-5.6-sol", 25000),
        Event {
            turn: "a",
            ..event("gpt-6-sol", 50000)
        },
        Event {
            turn: "b",
            ..event("gpt-6-sol", 50000)
        },
        Event {
            turn: "c",
            ..event("gpt-6-sol", 50000)
        },
    ])?;
    let table = primary(&html);
    assert_eq!(table.matches("$0.1000").count(), 4);
    assert!(!table.contains("0.10000000000000002"));
    let details = between(
        &html,
        r#"<table class="project-economics-legacy""#,
        "</table>",
    );
    for (model, n, amount) in [
        ("gpt-5.6-sol", 1, "0.1"),
        ("gpt-6-sol", 3, "0.10000000000000002"),
    ] {
        let start = format!(r#"<th scope="row">{model}</th>"#);
        let row = between(details, &start, "</tr>");
        let exact = format!("Exact: ${amount}</small>");
        assert_eq!(row.matches(&exact).count(), 2);
        for unit in ["responses", "turns"] {
            assert!(row.contains(&format!(
                "Exact API-equivalent USD ${amount}; {n} of {n} {unit} priceable"
            )));
        }
    }
    Ok(())
}

#[test]
fn tiny_prices_split_only_until_the_precision_cap() {
    assert_eq!(
        adaptive_usd(&[Some(0.), Some(0.00001234), Some(0.00001235), None]),
        ["$0.0000", "$0.0000123", "$0.0000124", "Unavailable"]
    );
    assert_eq!(adaptive_usd(&[Some(0.00000012)]), ["$0.0000001"]);
    assert_eq!(
        adaptive_usd(&[Some(0.), Some(0.00000012), Some(0.00000013)]),
        ["$0.0000", "$0.00000012", "$0.00000013"]
    );
    assert_eq!(
        adaptive_usd(&[Some(0.0261312345), Some(0.24255351)]),
        ["$0.0261", "$0.2426"]
    );
    assert_eq!(
        adaptive_usd(&[Some(0.1), Some(0.10000000000000002)]),
        ["$0.1000", "$0.1000"]
    );
    assert_eq!(
        adaptive_usd(&[Some(0.), Some(1e-13), Some(2e-13)]),
        ["$0.0000", "<$0.000000001", "<$0.000000001"]
    );
}

#[test]
fn compact_tokens_per_turn_distinguish_an_absent_denominator() -> Result<()> {
    let html = report(&[
        event("gpt-6-sol", 999),
        event("gpt-6-luna", 2400),
        event("gpt-6-astra", 1250000),
        Event {
            turn: "",
            ..event("gpt-5.6-sol", 100)
        },
    ])?;
    let table = primary(&html);
    for (model, expected) in [
        ("gpt-6-sol", "999"),
        ("gpt-6-luna", "2.4K"),
        ("gpt-6-astra", "1.25M"),
        ("gpt-5.6-sol", "Unavailable"),
    ] {
        let row = between(table, &format!(r#"<th scope="row">{model}</th>"#), "</tr>");
        let cell = row.split("<td ").nth(4).unwrap();
        assert_eq!(between(cell, ">", "</td>"), expected);
    }
    Ok(())
}
