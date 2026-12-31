//! Independent examples. Do not compute expected discounts from the rate book.
use anyhow::Result;
use rusqlite::Connection;
use usage_query::{Tokens, Totals};

const MIXED: Tokens = [100_000, 80_000, 5_000, 2_000, 700, 102_000];
const EFFECTIVE: i64 = 1_796_947_200_000_000;

fn example(model: &str, instant: i64, counts: Tokens) -> Result<Totals> {
    let db = Connection::open_in_memory()?;
    db.execute_batch("create table ledger_models(model_id integer primary key,model_key text)")?;
    db.execute("insert into ledger_models values(1,?1)", [model])?;
    let prices = usage_account::price_book(&db)?;
    Totals::response(counts, prices.model(1)?.quote(counts, instant))
}

fn close(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 1e-12, "{actual} vs {expected}");
}

#[test]
fn read_discount_prices_inclusive_input_once_at_each_event_tier() -> Result<()> {
    let mut a = example("gpt-6.3-astra", EFFECTIVE, MIXED)?;
    assert_eq!(a.covered_reads, 80_000);
    assert_eq!(a.tokens, MIXED);
    assert!(!a.inconsistent);
    for (v, want) in a.usd_parts.into_iter().zip([0.12, 0.032, 0.05, 0.08]) {
        close(v, want);
    }
    close(a.usd, 0.282);
    close(a.read_discount, 0.608);
    close(a.usd + a.read_discount, 0.890);
    // Standard credits use the regular input rate for writes (not 25 x USD).
    close(a.credits, 6.8);
    for (n, cost, discount) in [(272_000, 0.738, 1.52), (272_001, 1.436016, 3.04)] {
        let b = example(
            "gpt-6.3-astra",
            EFFECTIVE,
            [n, 200_000, 1_000, 2_000, 700, n + 2_000],
        )?;
        close(b.usd, cost);
        close(b.read_discount, discount);
        a.add(&b);
    }
    close(a.read_discount, 5.168);
    assert_eq!(a.covered_reads, 480_000);
    Ok(())
}

#[test]
fn missing_excluded_and_contradictory_reads_never_create_savings() -> Result<()> {
    let mut group = Totals::default();
    let valid = example("gpt-6.3-astra", EFFECTIVE, MIXED)?;
    let early = example("gpt-6.3-astra", EFFECTIVE - 1, MIXED)?;
    let excluded = example("codex-auto-review", EFFECTIVE, MIXED)?;
    let other = example("unknown", EFFECTIVE, [10000, 8000, 0, 500, 120, 10500])?;
    assert_eq!((early.unknown_usd, excluded.excluded), (102_000, 102_000));
    for t in [&early, &excluded, &other] {
        assert_eq!((t.covered_reads, t.read_discount), (0, 0.));
    }
    group.add(&valid);
    group.add(&other);
    assert_eq!((group.covered_reads, group.tokens[1]), (80_000, 88_000));
    assert_eq!(group.unknown_usd_parts, [2_000, 8_000, 0, 500]);
    close(group.read_discount, 0.608);
    let zero = example("gpt-6.3-astra", EFFECTIVE, [1, 0, 0, 0, 0, 1])?;
    assert_eq!(
        (zero.covered_reads, zero.read_discount, zero.unpriced()),
        (0, 0., 0)
    );
    let invalid = example("gpt-6.3-astra", EFFECTIVE, [10, 9, 2, 0, 0, 10])?;
    assert_eq!(invalid.covered_reads, 0);
    group.add(&invalid);
    assert!(group.inconsistent);
    Ok(())
}
