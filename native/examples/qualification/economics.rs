//! Pin small amounts to actual model rates, not a synthesized table.
use crate::breakdown::base;
use crate::ledger::{Event, Ledger, event};
use anyhow::Result;
use serde_json::{Value, json};

pub fn cases() -> Result<Value> {
    let rows = [
        ("turn-a", "gpt-6.1-sol", 1200),
        ("turn-a", "gpt-6.1-sol", 1200),
        ("turn-a", "gpt-6-astra", 2613),
        ("turn-b", "gpt-6-astra", 2613),
        ("turn-c", "gpt-6-astra", 2613),
        ("turn-d", "gpt-6-luna", 123),
        ("turn-e", "gpt-5.6-luna", 62),
        ("turn-f", "gpt-5.6-sol", 60639),
        ("turn-zero", "gpt-6-sol", 0),
        ("turn-unpriced", "unknown-model-no-price", 80),
        ("", "unknown-model-no-turn", 40),
    ]
    .map(|(turn, model, n)| Event {
        turn,
        ..event(model, n)
    });
    let page = Ledger::new(&rows, |_| Ok(()))?.report(&base("all"))?;
    Ok(json!({"views":[{"scenario":"within-project-model-comparison","html":page["html"]}]}))
}
