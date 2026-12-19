use crate::state::State;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const CONFLICT: &str = "stale append checkpoint: unverified row in recovered continuation";
pub const GAP: &str = "paginated_history_opening_counter_unavailable";
const KEYS: [&str; 6] = [
    "input_tokens",
    "cached_input_tokens",
    "cache_write_input_tokens",
    "output_tokens",
    "reasoning_output_tokens",
    "total_tokens",
];

#[derive(Clone, Copy, Default, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Usage {
    pub input_tokens: i64,
    pub cached_input_tokens: i64,
    pub cache_write_input_tokens: i64,
    pub output_tokens: i64,
    pub reasoning_output_tokens: i64,
    pub total_tokens: i64,
}

impl Usage {
    pub fn array(self) -> [i64; 6] {
        [
            self.input_tokens,
            self.cached_input_tokens,
            self.cache_write_input_tokens,
            self.output_tokens,
            self.reasoning_output_tokens,
            self.total_tokens,
        ]
    }
    fn from_array(
        [
            input_tokens,
            cached_input_tokens,
            cache_write_input_tokens,
            output_tokens,
            reasoning_output_tokens,
            total_tokens,
        ]: [i64; 6],
    ) -> Self {
        Self {
            input_tokens,
            cached_input_tokens,
            cache_write_input_tokens,
            output_tokens,
            reasoning_output_tokens,
            total_tokens,
        }
    }

    fn ordinary(v: &Value) -> Result<Self> {
        ensure!(v.is_object(), "invalid token counter");
        let mut a = [0; 6];
        for (i, k) in KEYS.iter().enumerate() {
            let value = &v[*k];
            a[i] = match value {
                Value::Number(n) => n
                    .as_i64()
                    .or_else(|| {
                        n.as_f64()
                            .filter(|x| x.abs() < i64::MAX as f64)
                            .map(|x| x as i64)
                    })
                    .ok_or_else(|| anyhow::anyhow!("counter overflow"))?,
                Value::String(s) => s.trim().parse().unwrap_or(0),
                Value::Bool(b) => i64::from(*b),
                _ => 0,
            };
            ensure!(a[i] >= 0, "negative token counter");
        }
        Ok(Self::from_array(a))
    }
    pub fn strict(v: &Value) -> Option<Self> {
        let mut a = [0; 6];
        for (i, k) in KEYS.iter().enumerate() {
            a[i] = match v.get(*k) {
                None if !matches!(i, 0 | 3 | 5) => 0,
                Some(value) => value.as_i64().filter(|n| *n >= 0)?,
                _ => return None,
            };
        }
        Some(Self::from_array(a))
    }
    pub fn verified(v: &Value) -> Option<Self> {
        Self::strict(v).filter(Self::consistent)
    }
    pub(crate) fn consistent(&self) -> bool {
        self.input_tokens.checked_add(self.output_tokens) == Some(self.total_tokens)
            && self.cached_input_tokens <= self.input_tokens - self.cache_write_input_tokens
            && self.reasoning_output_tokens <= self.output_tokens
    }
    pub fn covers(self, other: Self) -> bool {
        self.array().iter().zip(other.array()).all(|(&a, b)| a >= b)
    }
    fn delta(self, prior: Self) -> Option<Self> {
        if self.total_tokens <= prior.total_tokens {
            return None;
        }
        let mut a = self.array();
        for (n, p) in a.iter_mut().zip(prior.array()) {
            *n = (*n - p).max(0);
        }
        Some(Self::from_array(a))
    }
}

impl State {
    pub fn counter(
        &mut self,
        v: &Value,
        ordinal: Option<u64>,
        timed: bool,
    ) -> Result<Option<Usage>> {
        let previous = self.previous_usage;
        if let Some(last) = self.history_gap_ordinal {
            // A missing opening has no absolute authority. Never bridge an invalid
            // row or take the first usable sample as a charge.
            let Some(ord) = ordinal.filter(|o| *o > last) else {
                self.previous_usage = None;
                return Ok(None);
            };
            self.history_gap_ordinal = Some(ord);
            self.previous_usage = Usage::verified(v);
            return Ok(self
                .previous_usage
                .zip(previous)
                .filter(|(a, b)| timed && a.covers(*b))
                .and_then(|(a, b)| a.delta(b)));
        }
        let current = Usage::ordinary(v)?;
        if self.history_baseline_pending {
            ensure!(
                previous.is_some_and(|p| current.covers(p)),
                "paginated_history_counter_precedes_baseline"
            );
            self.history_baseline_pending = false;
        }
        self.previous_usage = Some(current);
        Ok(current.delta(previous.unwrap_or_default()))
    }

    // Outer None means skip replayed rows, *including* any context changes.
    pub fn recovered(
        &mut self,
        row: &Value,
        timed: bool,
        last: u64,
    ) -> Result<Option<Option<Usage>>> {
        let ord = row["ordinal"]
            .as_u64()
            .ok_or_else(|| anyhow::anyhow!(CONFLICT))?;
        let p = &row["payload"];
        let mut delta = None;
        if row["type"] == "event_msg" && p["type"] == "token_count" {
            let info = &p["info"];
            ensure!(info.is_null() || info.is_object(), CONFLICT);
            let v = &info["total_token_usage"];
            if v.is_null() {
                ensure!(info["last_token_usage"].is_null(), CONFLICT);
            } else {
                let current = Usage::verified(v).ok_or_else(|| anyhow::anyhow!(CONFLICT))?;
                let previous = self
                    .previous_usage
                    .ok_or_else(|| anyhow::anyhow!(CONFLICT))?;
                if ord <= last {
                    ensure!(previous.covers(current), CONFLICT);
                    return Ok(None);
                }
                ensure!(timed && current.covers(previous), CONFLICT);
                delta = current.delta(previous);
                ensure!(
                    delta
                        .as_ref()
                        .map_or(current == previous, Usage::consistent),
                    CONFLICT
                );
                self.previous_usage = Some(current);
                if self.history_gap_ordinal.is_some() {
                    self.history_gap_ordinal = Some(ord);
                }
            }
        }
        if ord <= last {
            return Ok(None);
        }
        ensure!(row["type"] != "session_meta", CONFLICT);
        self.rebound_ordinal = Some(ord);
        Ok(Some(delta))
    }
}
