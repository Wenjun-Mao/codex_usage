use crate::calendar::{micros, seconds};
use crate::db::Db;
use anyhow::{Result, ensure};
use serde_json::{Value, json};

fn decimal(s: &str) -> Result<(i128, usize)> {
    // Stored balances are normalized decimal strings, never floats.
    let negative = s.starts_with('-');
    let s = s.strip_prefix('-').unwrap_or(s);
    let (whole, fraction) = s.split_once('.').unwrap_or((s, ""));
    ensure!(
        whole.len() <= 19
            && !whole.is_empty()
            && fraction.len() <= 18
            && s.bytes().all(|b| b == b'.' || b.is_ascii_digit()),
        "unsupported decimal"
    );
    let raw = whole.parse::<i128>()? * 10i128.pow(fraction.len() as u32)
        + if fraction.is_empty() {
            0
        } else {
            fraction.parse::<i128>()?
        };
    ensure!(
        (!negative || raw == 0) && raw <= 10i128.pow(18 + fraction.len() as u32),
        "invalid balance"
    );
    Ok((raw, fraction.len()))
}

fn change(after: &str, before: &str) -> Result<String> {
    let (a, x) = decimal(after)?;
    let (b, y) = decimal(before)?;
    let n = x.max(y);
    let v = a * 10i128.pow((n - x) as u32) - b * 10i128.pow((n - y) as u32);
    let base = 10i128.pow(n as u32);
    // Decimal subtraction preserves a negative zero only for (-0) - (+0).
    let negative_zero = v == 0 && after.starts_with('-') && !before.starts_with('-');
    let sign = if v < 0 || negative_zero { "-" } else { "" };
    Ok(if n == 0 {
        format!("{sign}{}", v.abs())
    } else {
        format!("{sign}{}.{:0n$}", v.abs() / base, v.abs() % base)
    })
}

struct Reading {
    id: i64,
    stamp: String,
    t: f64,
    plan: String,
    balance: Option<String>,
    unlimited: Option<i64>,
    has: Option<i64>,
    diagnostic: Option<String>,
}

impl Reading {
    fn valid(&self) -> bool {
        self.balance.is_some() && self.diagnostic.as_deref().unwrap_or("").is_empty()
    }

    fn compare(&self, p: &Self, history: bool) -> Result<(Option<String>, &'static str)> {
        let reason = if !self.valid() || !p.valid() {
            "missing or invalid balance"
        } else if self.unlimited == Some(1) || p.unlimited == Some(1) {
            "unlimited balance"
        } else if (!history && self.plan.is_empty()) || self.plan != p.plan {
            "plan unavailable or changed"
        } else if if history {
            self.stamp <= p.stamp
        } else {
            self.t <= p.t
        } {
            "nonchronological captures"
        } else {
            ""
        };
        let delta = if reason.is_empty() {
            Some(change(
                self.balance.as_ref().unwrap(),
                p.balance.as_ref().unwrap(),
            )?)
        } else {
            None
        };
        Ok((delta, reason))
    }

    fn export(&self, delta: Option<String>) -> Value {
        json!({"timestamp":self.stamp,"balance":self.balance,"has_credits":self.has,
            "unlimited":self.unlimited,"diagnostic":self.diagnostic,"change":delta})
    }
}

pub fn read(db: &Db) -> Result<(Value, Vec<(f64, Value)>)> {
    let mut rows = Vec::new();
    db.each(
        "select r.read_id,r.timestamp,r.plan,c.balance,c.unlimited,c.has_credits,c.diagnostic
        from quota_reads r left join credit_observations c using(read_id) order by r.read_id",
        |r| {
            let stamp = r.text(1)?;
            let balance = r.nullable_text(3)?;
            if let Some(s) = balance {
                decimal(s)?;
            }
            rows.push(Reading {
                id: r.int(0)?,
                stamp: stamp.into(),
                t: seconds(micros(stamp)?),
                plan: r.text(2)?.into(),
                balance: balance.map(String::from),
                unlimited: r.optional(4)?,
                has: r.optional(5)?,
                diagnostic: r.nullable_text(6)?.map(String::from),
            });
            Ok(())
        },
    )?;
    // Credit history walks credit-bearing reads only; chart deltas must
    // retain intervening reads even when they lack any credit information.
    let history: Vec<_> = rows
        .iter()
        .rev()
        .filter(|v| v.diagnostic.is_some())
        .collect();
    let mut observations = Vec::new();
    for (i, item) in history.iter().take(100).enumerate() {
        let delta = if let Some(p) = history.get(i + 1) {
            item.compare(p, true)?.0
        } else {
            None
        };
        observations.push(item.export(delta));
    }
    let mut points = Vec::with_capacity(rows.len());
    for (i, row) in rows.iter().enumerate() {
        let (delta, reason) = if i == 0 {
            (None, "first retained capture")
        } else {
            row.compare(&rows[i - 1], false)?
        };
        let mut exported = row.export(delta);
        exported["read_id"] = row.id.into();
        exported["plan"] = json!(row.plan);
        exported["reason"] = reason.into();
        exported["origin"] = if i > 0 {
            json!(rows[i - 1].stamp)
        } else {
            Value::Null
        };
        points.push((row.t, exported));
    }
    Ok((
        json!({"count":history.len(),"observations":observations}),
        points,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_zero_preserves_scale_and_decimal_subtraction() -> Result<()> {
        assert_eq!(change("-0", "0")?, "-0");
        assert_eq!(change("-0.00", "0.000")?, "-0.000");
        assert_eq!(change("-0.0", "-0.00")?, "0.00");
        assert_eq!(change("0", "-0.00")?, "0.00");
        assert_eq!(change("1.250", "-0.00")?, "1.250");
        assert_eq!(change("-0.00", "1.250")?, "-1.250");
        for invalid in ["-1", "-0.000000000000000001", "--0", "-", "-.0"] {
            assert!(decimal(invalid).is_err(), "{invalid}");
        }
        Ok(())
    }

    #[test]
    fn exact_scaled_difference() -> Result<()> {
        assert_eq!(change("987.7500", "1000.25")?, "-12.5000");
        assert_eq!(
            change(
                "1000000000000000000",
                "999999999999999999.999999999999999999"
            )?,
            "0.000000000000000001"
        );
        assert_eq!(change("0.00", "0")?, "0.00");
        assert!(decimal("1e3").is_err());
        Ok(())
    }
}
