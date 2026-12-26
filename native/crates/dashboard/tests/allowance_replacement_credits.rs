// The reader caps history at 100. Exercise the production renderer with a
// smaller visible slice, independently of the reader's current page size.
#[path = "../src/allowance/balance.rs"]
pub mod credit_renderer;
#[path = "allowance_replacement_fixture.rs"]
pub mod fixture;
#[path = "../src/allowance/time.rs"]
pub mod time;
use anyhow::Result;
use fixture::*;
use serde_json::{Value, json};

fn balance(i: i32, s: &'static str) -> Reading {
    Reading {
        balance: Some(s),
        credits: Some(2),
        ..point(36. + f64::from(i) / 4., 40.)
    }
}

fn deltas(out: &Output) -> Value {
    let rows = out.report["credits"]["observations"].as_array().unwrap();
    Value::Array(
        rows.iter()
            .map(|r| r.get("change").expect("missing credit change").clone())
            .collect(),
    )
}

#[test]
fn missing_balance_is_stale_and_breaks_the_delta_chain() -> Result<()> {
    let missing = Reading {
        balance: None,
        diagnostic: "credits_unavailable",
        ..balance(1, "")
    };
    let mut c = case([balance(0, "62500"), missing]);
    c.age = 300;
    let out = c.run()?;
    let current = &out.report["status"]["credits"];
    assert_eq!(current["freshness"], "stale");
    assert_eq!(current["balance"], "62500");
    c.live.push(balance(2, "62000"));
    let out = c.run()?;
    assert_eq!(deltas(&out), json!([null, null, null]));
    assert_eq!(
        out.report["credits"]["observations"][1].get("balance"),
        Some(&Value::Null)
    );
    Ok(())
}

#[test]
fn adjustment_and_plan_change_are_not_depletion() -> Result<()> {
    let out = case([
        balance(0, "0"),
        balance(1, "500"),
        Reading {
            plan: "plus",
            ..balance(2, "100")
        },
    ])
    .run()?;
    assert_eq!(deltas(&out), json!([null, "500", null]));
    Ok(())
}

#[test]
fn malformed_and_unlimited_readings_are_not_numeric() -> Result<()> {
    let mut c = case([
        Reading {
            unlimited: true,
            ..balance(0, "0")
        },
        balance(1, "62500"),
        Reading {
            balance: None,
            diagnostic: "invalid_credit_balance",
            ..balance(2, "")
        },
    ]);
    c.age = 300;
    let out = c.run()?;
    assert_eq!(deltas(&out), json!([null, null, null]));
    assert_eq!(out.report["status"]["credits"]["freshness"], "stale");
    Ok(())
}

#[test]
fn history_is_bounded_and_preserves_the_last_decimal_place() -> Result<()> {
    let mut rows = (0..105)
        .map(|i| balance(i, "1000000000000000000"))
        .collect::<Vec<_>>();
    rows.push(balance(106, "999999999999999999.999999999999999999"));
    let out = case(rows).run()?;
    assert_eq!(out.report["credits"]["count"], 106);
    assert_eq!(deltas(&out).as_array().unwrap().len(), 100);
    assert_eq!(deltas(&out)[0], "-0.000000000000000001");
    assert!(out.html.contains("Newest 100 of 106 captures"));
    Ok(())
}

#[test]
fn compact_amounts_do_not_double_round_or_erase_tiny_changes() -> Result<()> {
    for (s, shown) in [
        ("0", "0.00"),
        ("62500", "62,500.00"),
        ("0.004", "&lt;0.01"),
        (
            "999999999999999999.994999999999999999",
            "999,999,999,999,999,999.99",
        ),
    ] {
        let out = case([balance(0, s)]).run()?;
        assert!(
            out.html
                .contains(&format!("Exact balance: {s}\">{shown} credits</span>"))
        );
        assert!(
            out.html
                .contains(&format!("Exact balance: {s}\">{shown}</td>"))
        );
    }
    let out = case([balance(0, "0.004"), balance(1, "0")]).run()?;
    assert!(
        out.html
            .contains("Exact change: -0.004\">Decrease: &lt;0.01</td>")
    );
    Ok(())
}

#[test]
fn unknown_stale_unlimited_and_tiny_headings_are_distinct() -> Result<()> {
    let unlimited = case([Reading {
        unlimited: true,
        ..balance(0, "0")
    }])
    .run()?
    .html;
    assert!(unlimited.contains("Unlimited credits"));
    assert!(!unlimited.contains("0.00 credits"));
    let mut c = case([balance(0, "61964.8392100000")]);
    c.timezone = "America/Toronto";
    let fresh = c.run()?.html;
    assert!(fresh.contains(
        "title=\"Current balance · 2026-10-02 08:00 EDT · Exact balance: 61964.8392100000\""
    ));
    c.age = 7200;
    let stale = c.run()?.html;
    assert!(stale.contains("61,964.84 credits · last known"));
    assert!(stale.contains("title=\"Last known balance"));
    let unknown = case([Reading {
        balance: None,
        diagnostic: "credits_unavailable",
        ..balance(0, "")
    }])
    .run()?
    .html;
    assert!(!unknown.contains("class=\"allowance-credit-balance\""));
    assert!(unknown.contains("Credit balance unavailable"));
    assert!(!unknown.contains("0.00 credits"));
    assert!(
        case([balance(0, "0.004")])
            .run()?
            .html
            .contains("&lt;0.01 credits")
    );
    Ok(())
}

#[test]
fn changes_are_account_wide_adjustments_not_token_bills() -> Result<()> {
    let mut rows = (0..497).map(|i| balance(i, "61500")).collect::<Vec<_>>();
    rows.extend([
        balance(497, "61500"),
        balance(498, "62000"),
        balance(499, "61964.83921"),
    ]);
    let short = case(&rows[497..]).run()?;
    assert!(short.html.contains("Newest 3 of 3 captures"));
    let mut out = case(rows).run()?;
    let full = credit_renderer::details(&out.report, chrono_tz::UTC);
    assert!(out.html.contains(&full));
    out.report["credits"]["observations"]
        .as_array_mut()
        .unwrap()
        .truncate(3);
    assert_eq!(deltas(&out), json!(["-35.16079", "500", "0"]));
    let slice = credit_renderer::details(&out.report, chrono_tz::UTC);
    for (html, count) in [
        (&out.html, "Newest 100 of 500 captures"),
        (&slice, "Newest 3 of 500 captures"),
    ] {
        for expected in [
            count,
            "Decrease: 35.16",
            "Increase: 500.00",
            "No change",
            "Account-wide balance changes may include adjustments",
            "token-based estimated credits",
            "title=\"Exact change: -35.16079\"",
        ] {
            assert!(html.contains(expected), "{expected}");
        }
        assert!(!html.to_lowercase().contains("spent since baseline"));
    }
    Ok(())
}
