use crate::model::field;
use serde_json::Value;

#[derive(Default, PartialEq)]
pub(crate) struct Credits {
    pub balance: Option<String>,
    pub has_credits: Option<bool>,
    pub unlimited: Option<bool>,
    pub diagnostic: &'static str,
}

// Decimal metadata is not a floating-point amount. Retain trailing zeros and
// account for the exponent before checking the supported scale and magnitude.
fn decimal(raw: &Value) -> Option<String> {
    if let Some(n) = raw.as_u64() {
        return (n <= 1_000_000_000_000_000_000).then(|| n.to_string());
    }
    let source = raw.as_str()?;
    if source.len() > 64 {
        return None;
    }
    let clean = source.trim().replace('_', "");
    let negative = clean.starts_with('-');
    let unsigned = clean.strip_prefix(['+', '-']).unwrap_or(&clean);
    let (mantissa, exp) = match unsigned.split_once(['e', 'E']) {
        Some((digits, e)) => (digits, e.parse::<i32>().ok()?),
        None => (unsigned, 0),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = format!("{whole}{fraction}");
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let scale = (fraction.len() as i32).checked_sub(exp)?;
    if !(-18..=18).contains(&scale) {
        return None;
    }
    let significant = digits.trim_start_matches('0');
    if negative && !significant.is_empty() {
        return None;
    }
    let mut fixed = if significant.is_empty() {
        "0".to_string()
    } else if scale < 0 {
        format!("{}{}", significant, "0".repeat((-scale) as usize))
    } else {
        significant.to_string()
    };
    if scale > 0 {
        let width = scale as usize + 1;
        fixed = format!("{fixed:0>width$}");
        fixed.insert(fixed.len() - scale as usize, '.');
    }
    let (major, minor) = fixed.split_once('.').unwrap_or((&fixed, ""));
    let bound = "1000000000000000000";
    if major.len() > bound.len()
        || (major.len() == bound.len() && (major != bound || !minor.trim_matches('0').is_empty()))
    {
        return None;
    }
    if negative {
        fixed.insert(0, '-');
    }
    Some(fixed)
}

impl Credits {
    fn error(diagnostic: &'static str) -> Self {
        Self {
            diagnostic,
            ..Self::default()
        }
    }

    fn parse(v: &Value) -> Self {
        let has = field(v, "hasCredits", "has_credits");
        let unlimited = &v["unlimited"];
        let balance = decimal(&v["balance"]);
        let diagnostic = if !v.is_object()
            || !(has.is_boolean() || has.is_null())
            || !(unlimited.is_boolean() || unlimited.is_null())
        {
            "invalid_credit_metadata"
        } else if !v["balance"].is_null() && balance.is_none() {
            "invalid_credit_balance"
        } else {
            ""
        };
        Self {
            balance,
            has_credits: has.as_bool(),
            unlimited: unlimited.as_bool(),
            diagnostic,
        }
    }

    fn comparable(&self) -> Option<&str> {
        let s = self.balance.as_deref()?.trim_start_matches('-');
        Some(if s.contains('.') {
            s.trim_end_matches('0').trim_end_matches('.')
        } else {
            s
        })
    }

    pub fn read(limits: &Value) -> Self {
        let scopes = limits["rateLimitsByLimitId"].as_object();
        if scopes.is_some_and(|b| b.len() > 64) {
            return Self::error("too_many_credit_buckets");
        }
        let mut readings = std::iter::once(limits.get("rateLimits").unwrap_or(limits))
            .chain(scopes.into_iter().flat_map(|b| b.values()))
            .filter_map(|b| b.get("credits").filter(|v| !v.is_null()))
            .map(Self::parse);
        let Some(first) = readings.next() else {
            return Self::error("credits_unavailable");
        };
        if readings.any(|v| {
            v.comparable() != first.comparable()
                || v.unlimited != first.unlimited
                || v.has_credits != first.has_credits
                || v.diagnostic != first.diagnostic
        }) {
            return Self::error("conflicting_credit_balances");
        }
        first
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn preserve_exact_scale_and_bounds() {
        for (s, expected) in [
            ("001.200", "1.200"),
            ("1.2e3", "1200"),
            ("1e-18", "0.000000000000000001"),
            ("1.000e-2", "0.01000"),
            ("1e18", "1000000000000000000"),
            ("-0.00", "-0.00"),
        ] {
            assert_eq!(decimal(&json!(s)).as_deref(), Some(expected));
        }
        for val in [
            json!("1e19"),
            json!("1e-19"),
            json!("1000000000000000000.001"),
            json!("NaN"),
            json!("-1"),
            json!(0.2),
            json!(true),
            json!("1e-2147483648"),
        ] {
            assert!(decimal(&val).is_none());
        }
    }
    #[test]
    fn repeated_balances_are_not_additive() {
        let mut v = json!({"rateLimits":{"credits":{"balance":"1.000"}},
            "rateLimitsByLimitId":{"other":{"credits":{"balance":1}}}});
        assert_eq!(Credits::read(&v).balance.as_deref(), Some("1.000"));
        v["rateLimits"]["credits"]["unlimited"] = json!(false);
        assert_eq!(Credits::read(&v).diagnostic, "conflicting_credit_balances");
        assert_eq!(
            Credits::read(&json!({"credits":{"hasCredits":1}})).diagnostic,
            "invalid_credit_metadata"
        );
    }
}
