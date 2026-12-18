use crate::Filter;
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Datelike, Days, LocalResult, NaiveDate, Offset, TimeZone, Timelike, Utc};
use chrono_tz::Tz;
use rusqlite::Connection;
use serde::Serialize;
use serde_json::json;
use std::collections::BTreeMap;
use usage_query::{Query, first, parse_date};
use usage_view::digest;

#[derive(Serialize)]
pub(super) struct Nav {
    pub scope: String,
    pub granularity: &'static str,
    pub min_date: NaiveDate,
    pub max_date: NaiveDate,
    pub window_start: NaiveDate,
    pub window_end: NaiveDate,
    pub previous: Option<NaiveDate>,
    pub next: Option<NaiveDate>,
}

pub(super) fn local(us: i64, tz: Tz) -> Result<DateTime<Tz>> {
    let t = DateTime::<Utc>::from_timestamp_micros(us)
        .context("invalid speed timestamp")?
        .with_timezone(&tz);
    ensure!(
        (1..=9999).contains(&t.year()),
        "speed timestamp outside calendar"
    );
    Ok(t)
}

fn valid_scope(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
}

impl Nav {
    pub fn new(db: &Connection, f: &Filter, q: &Query, today: NaiveDate) -> Result<Self> {
        let range = first(q, "range").unwrap_or("all");
        let default = if matches!(range, "today" | "yesterday") {
            "hourly"
        } else {
            "daily"
        };
        let date = |us| local(us, f.timezone).map(|d| d.date_naive());
        let end = match f.end_us {
            Some(stop) => date(stop.checked_sub(1).context("invalid speed end")?)?,
            None => today,
        };
        let start = match f.start_us {
            Some(us) => date(us)?,
            None => {
                let earliest: Option<i64> = db.query_row(
                    "SELECT min(timestamp_us) FROM ledger_usage_events",
                    [],
                    |r| r.get(0),
                )?;
                earliest.map(date).transpose()?.unwrap_or(end).min(end)
            }
        };
        ensure!(
            start <= end && (1..=9999).contains(&end.year()),
            "invalid speed range"
        );
        let scope = if valid_scope(f.scope) {
            f.scope.to_owned()
        } else {
            let mut keys = f.projects.to_vec();
            keys.sort();
            keys.dedup();
            digest(&json!([
                f.scope,
                range,
                f.start_us,
                f.end_us,
                keys,
                f.timezone.name()
            ]))
        };
        Self::window(q, scope, start, end, default)
    }

    pub fn page(&self, q: &Query) -> Result<Self> {
        Self::window(
            q,
            self.scope.clone(),
            self.min_date,
            self.max_date,
            self.granularity,
        )
    }

    fn window(
        q: &Query,
        scope: String,
        start: NaiveDate,
        end: NaiveDate,
        default: &'static str,
    ) -> Result<Self> {
        let granularity = match first(q, "speed_granularity") {
            None => default,
            Some("daily") => "daily",
            Some("hourly") => "hourly",
            _ => anyhow::bail!("speed granularity must be daily or hourly"),
        };
        let prior = first(q, "speed_window_scope");
        ensure!(prior.is_none_or(valid_scope), "invalid speed window scope");
        let latest = start.max(end - Days::new(6));
        let mut chosen = first(q, "speed_window_start")
            .map(parse_date)
            .transpose()?
            .unwrap_or(latest);
        if prior.is_some_and(|old| old != scope) {
            chosen = chosen.clamp(start, end);
        }
        ensure!(
            (start..=end).contains(&chosen),
            "speed window is outside the selected range"
        );
        let window_end = (chosen + Days::new(6)).min(end);
        Ok(Self {
            scope,
            granularity,
            min_date: start,
            max_date: end,
            window_start: chosen,
            window_end,
            previous: (chosen > start).then(|| start.max(chosen - Days::new(7))),
            next: (window_end < end).then(|| latest.min(chosen + Days::new(7))),
        })
    }
    pub fn days(&self) -> usize {
        (self.max_date - self.min_date).num_days() as usize + 1
    }
    pub fn day_index(&self, d: NaiveDate) -> usize {
        (d - self.min_date).num_days() as usize
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(super) struct Hour {
    day: NaiveDate,
    hour: u32,
    offset: i32,
}

impl From<DateTime<Tz>> for Hour {
    fn from(t: DateTime<Tz>) -> Self {
        Self {
            day: t.date_naive(),
            hour: t.hour(),
            offset: t.offset().fix().local_minus_utc(),
        }
    }
}
impl Hour {
    pub fn label(self) -> String {
        let sign = if self.offset < 0 { '-' } else { '+' };
        let s = self.offset.unsigned_abs();
        let mut label = format!(
            "{}T{:02}:00:00{sign}{:02}:{:02}",
            self.day,
            self.hour,
            s / 3600,
            s / 60 % 60
        );
        if !s.is_multiple_of(60) {
            label.push_str(&format!(":{:02}", s % 60));
        }
        label
    }
}

// Use valid instants, not the rounded labels' nominal UTC times: those
// coincide across some partial-hour jumps (e.g. Pacific/Chatham).
pub(super) fn hours(start: NaiveDate, end: NaiveDate, tz: Tz) -> Vec<Hour> {
    let mut observed = BTreeMap::new();
    for day in start.iter_days().take_while(|d| *d <= end) {
        for h in 0..24 {
            for m in [0, 59] {
                let wall = day.and_hms_opt(h, m, m).unwrap();
                let mut record = |t: DateTime<Tz>| {
                    observed.entry(Hour::from(t)).or_insert(t.timestamp());
                };
                match tz.from_local_datetime(&wall) {
                    LocalResult::Single(t) => record(t),
                    LocalResult::Ambiguous(a, b) => {
                        record(a);
                        record(b);
                    }
                    LocalResult::None => (),
                }
            }
        }
    }
    let mut pairs: Vec<_> = observed.into_iter().collect();
    pairs.sort_by_key(|(_, time)| *time);
    pairs.into_iter().map(|(hour, _)| hour).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;
    use usage_query::midnight;

    #[test]
    fn civil_buckets_follow_utc_instants_including_partial_hours() -> Result<()> {
        for (zone, dates) in [
            ("America/Toronto", ["2026-03-08", "2026-11-01"]),
            ("Australia/Lord_Howe", ["2026-04-05", "2026-10-04"]),
            ("Pacific/Chatham", ["2026-09-27", "2026-04-05"]),
        ] {
            let tz = zone.parse()?;
            for d in dates {
                let date = parse_date(d)?;
                let mut t = midnight(tz, date)?;
                let stop = midnight(tz, date.succ_opt().unwrap())?;
                let mut oracle = vec![];
                while t < stop {
                    oracle.push(
                        t.with_timezone(&tz)
                            .format("%Y-%m-%dT%H:00:00%:z")
                            .to_string(),
                    );
                    t += Duration::minutes(5);
                }
                oracle.dedup();
                assert_eq!(
                    hours(date, date, tz)
                        .into_iter()
                        .map(Hour::label)
                        .collect::<Vec<_>>(),
                    oracle,
                    "{zone} {d}"
                );
            }
        }
        Ok(())
    }
}
