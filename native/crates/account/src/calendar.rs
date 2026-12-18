//! Timestamp accounting is microsecond-exact before the report's binary64
//! arithmetic. No local-time conversion is needed for these instants.
use anyhow::{Result, ensure};
use chrono::DateTime;

pub const US: i64 = 1_000_000;

pub fn micros(stamp: &str) -> Result<i64> {
    let dt = DateTime::parse_from_rfc3339(stamp)?;
    ensure!(
        dt.timestamp_subsec_nanos() < 1_000_000_000,
        "leap second not supported"
    );
    Ok(dt.timestamp_micros())
}

pub fn seconds(us: i64) -> f64 {
    us as f64 / US as f64
}
