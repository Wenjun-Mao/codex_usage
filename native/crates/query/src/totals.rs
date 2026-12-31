use anyhow::{Result, ensure};
use serde::Serialize;
use usage_account::Charge;

pub type Tokens = [i64; 6];

/// Component order: ordinary input, cached reads, cache writes, output.
/// Keep event totals separate: grouping the four components before summing
/// would change rounding for long histories.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Totals {
    pub tokens: Tokens,
    pub responses: u64,
    pub usd: f64,
    pub credits: f64,
    pub excluded: i64,
    pub unknown_usd: i64,
    pub unknown_credits: i64,
    // Derived presentation data, not part of the historical export contract.
    #[serde(skip)]
    pub read_discount: f64,
    #[serde(skip)]
    pub covered_reads: i64,
    #[serde(skip)]
    pub inconsistent: bool,
    pub usd_parts: [f64; 4],
    pub credit_parts: [f64; 4],
    pub uncached_credits: f64,
    pub unknown_usd_parts: [i64; 4],
    pub unknown_credit_parts: [i64; 4],
}

impl Totals {
    pub fn response(t: Tokens, c: Charge) -> Result<Self> {
        ensure!(t.iter().all(|v| *v >= 0), "invalid negative token count");
        let parts = [
            t[0].saturating_sub(t[1]).saturating_sub(t[2]).max(0),
            t[1],
            t[2],
            t[3],
        ];
        let missing = c.usd.is_none() && !c.excluded;
        Ok(Self {
            tokens: t,
            responses: 1,
            usd: c.usd.unwrap_or_default(),
            credits: c.credits.unwrap_or_default(),
            excluded: if c.excluded { t[5] } else { 0 },
            unknown_usd: if missing { t[5] } else { 0 },
            unknown_credits: if c.credits.is_none() { t[5] } else { 0 },
            read_discount: c.read_discount.unwrap_or_default(),
            covered_reads: if c.read_discount.is_some() { t[1] } else { 0 },
            inconsistent: t[0].checked_add(t[3]) != Some(t[5]) || t[1] > t[0] - t[2] || t[4] > t[3],
            usd_parts: c.usd_parts,
            credit_parts: c.credit_parts,
            uncached_credits: c.credit_parts[0] + c.credit_parts[2],
            unknown_usd_parts: if c.usd.is_none() { parts } else { [0; 4] },
            unknown_credit_parts: if c.credits.is_none() { parts } else { [0; 4] },
        })
    }
    pub fn unpriced(&self) -> i64 {
        self.excluded + self.unknown_usd
    }
    pub fn total(&self) -> i64 {
        self.tokens[5]
    }
    pub fn add(&mut self, r: &Self) {
        for (n, x) in self.tokens.iter_mut().zip(r.tokens) {
            *n += x;
        }
        self.responses += r.responses;
        self.usd += r.usd;
        self.read_discount += r.read_discount;
        self.covered_reads += r.covered_reads;
        self.inconsistent |= r.inconsistent;
        self.credits += r.credits;
        self.excluded += r.excluded;
        self.unknown_usd += r.unknown_usd;
        self.unknown_credits += r.unknown_credits;
        self.uncached_credits += r.uncached_credits;
        for i in 0..4 {
            self.usd_parts[i] += r.usd_parts[i];
            self.credit_parts[i] += r.credit_parts[i];
            self.unknown_usd_parts[i] += r.unknown_usd_parts[i];
            self.unknown_credit_parts[i] += r.unknown_credit_parts[i];
        }
    }
}
pub fn categories(t: &Totals) -> Vec<serde_json::Value> {
    let [input, cached, write, output, _, total] = t.tokens;
    let ordinary = (input - cached).saturating_sub(write).max(0);
    let line = |category: &str, tokens: i64, cost: f64, credits: f64, api: i64, unknown: i64| {
        serde_json::json!({"category":category,"tokens":tokens,"api_cost_usd":cost,
            "estimated_standard_credits":credits,"api_unpriced_tokens":api,"credit_unpriced_tokens":unknown})
    };
    let part = |label: &str, n, i: usize| {
        line(
            label,
            n,
            t.usd_parts[i],
            t.credit_parts[i],
            t.unknown_usd_parts[i],
            t.unknown_credit_parts[i],
        )
    };
    vec![
        line(
            "Total",
            total,
            t.usd,
            t.credits,
            t.unpriced(),
            t.unknown_credits,
        ),
        line(
            "Input subtotal",
            input,
            t.usd_parts[..3].iter().sum(),
            t.uncached_credits + t.credit_parts[1],
            t.unknown_usd_parts[..3].iter().sum(),
            t.unknown_credit_parts[..3].iter().sum(),
        ),
        part("Cached input", cached, 1),
        part("Regular input", ordinary, 0),
        part("Cache write (reported)", write, 2),
        part("Output", output, 3),
    ]
}
