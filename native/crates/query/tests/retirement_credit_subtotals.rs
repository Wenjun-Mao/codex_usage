use anyhow::Result;
use chrono::{TimeZone, Utc};
use rusqlite::Connection;
use usage_query::Totals;

#[test]
fn uncached_credit_subtotals_survive_response_and_accumulation() -> Result<()> {
    let db = Connection::open_in_memory()?;
    db.execute_batch(
        "create table ledger_models(model_id integer primary key, model_key text);
         insert into ledger_models values (1,'gpt-5.3-codex'), (2,'gpt-5.6-sol'),
             (3,'gpt-6-astra'), (4,'gpt-6-sol');",
    )?;
    let prices = usage_account::price_book(&db)?;
    let midnight = |month, day| {
        Utc.with_ymd_and_hms(2026, month, day, 0, 0, 0)
            .unwrap()
            .timestamp_micros()
    };
    let plain = [1_000_000, 250_000, 0, 100_000, 0, 1_100_000];
    let writes = [1_000_000, 250_000, 200_000, 100_000, 0, 1_100_000];
    let long = [272_001, 72_001, 50_000, 100_000, 0, 372_001];
    let sol = [1_000_000, 200_000, 300_000, 100_000, 0, 1_100_000];

    // These are stored independently from the quote's four component amounts.
    let mut total = Totals::default();
    for (id, at, tokens, expected) in [
        (1, i64::MAX, plain, 32.8125),
        (2, midnight(7, 9), writes, 93.75),
        (2, midnight(7, 9), long, 25.),
        (3, midnight(9, 4), long, 50.),
        (4, midnight(9, 22), sol, 40.),
    ] {
        let model = prices.model(id)?;
        let value = Totals::response(tokens, model.quote(tokens, at))?;
        assert_eq!(value.unknown_credits, 0, "{}", model.name);
        assert_eq!(
            value.uncached_credits, expected,
            "{} {tokens:?}",
            model.name
        );
        total.add(&value);
    }
    assert_eq!(total.uncached_credits, 241.5625);
    Ok(())
}
