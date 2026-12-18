//! Preserve the two different v1 numeric contracts: six decimal places
//! for language totals, full precision for category breakdowns.
use serde_json::{Value, json};
use usage_query::Totals;

fn rounded(n: f64) -> f64 {
    // Decimal ties to even on the original binary value, without introducing
    // another rounding step by first multiplying through by a million.
    format!("{n:.6}").parse().expect("formatted amount")
}

pub fn usage(t: &Totals) -> Value {
    let [input, cached, write, output, reasoning, total] = t.tokens;
    let uncached = (input - cached).max(0);
    json!({"input_tokens":input,"cached_input_tokens":cached,"cache_write_input_tokens":write,
        "uncached_input_tokens":uncached,"ordinary_input_tokens":(uncached-write).max(0),
        "output_tokens":output,"reasoning_output_tokens":reasoning,"total_tokens":total})
}

fn missing(total: i64, [ordinary, cached, write, out]: [i64; 4]) -> Value {
    json!({"unpriced_tokens":total,"unpriced_ordinary_input_tokens":ordinary,
        "unpriced_cached_input_tokens":cached,"unpriced_cache_write_input_tokens":write,
        "unpriced_output_tokens":out})
}

pub fn language(t: &Totals) -> Value {
    let [ordinary, cached, write, out] = t.usd_parts;
    let mut usd = missing(t.unpriced(), t.unknown_usd_parts);
    usd["uncached_input_usd"] = rounded(ordinary + write).into();
    usd["ordinary_input_usd"] = rounded(ordinary).into();
    usd["cached_input_usd"] = rounded(cached).into();
    usd["cache_write_input_usd"] = rounded(write).into();
    usd["output_usd"] = rounded(out).into();
    usd["total_usd"] = rounded(t.usd).into();

    let [ordinary, cached, write, out] = t.credit_parts;
    let mut credits = missing(t.unknown_credits, t.unknown_credit_parts);
    credits["uncached_input_credits"] = rounded(t.uncached_credits).into();
    credits["ordinary_input_credits"] = rounded(ordinary).into();
    credits["cached_input_credits"] = rounded(cached).into();
    credits["cache_write_input_credits"] = rounded(write).into();
    credits["output_credits"] = rounded(out).into();
    credits["total_credits"] = rounded(t.credits).into();
    json!({"usage":usage(t),"api_cost":usd,"estimated_standard_credits":credits,"responses":t.responses})
}

#[cfg(test)]
mod tests {
    use super::*;
    use usage_query::categories;
    #[test]
    fn numeric_contract() {
        let t = Totals {
            tokens: [190, 40, 50, 20, 5, 210],
            responses: 1,
            usd: 0.0000125,
            usd_parts: [0.0000125, 0., 0., 0.],
            unknown_credits: 210,
            unknown_credit_parts: [100, 40, 50, 20],
            ..Totals::default()
        };
        assert_eq!(language(&t)["usage"]["ordinary_input_tokens"], 100);
        assert_eq!(language(&t)["api_cost"]["total_usd"], 0.000013);
        assert_eq!(categories(&t)[0]["api_cost_usd"], 0.0000125);
        assert_eq!(categories(&t)[1]["credit_unpriced_tokens"], 190);
        assert_eq!(rounded(0.0078125), 0.007812);
    }
}
