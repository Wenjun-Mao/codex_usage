use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Days, NaiveDate, Offset, SecondsFormat, Timelike, Utc};
use chrono_tz::Tz;
use rusqlite::{Connection, OptionalExtension};
use usage_account::Account;
use usage_query::{Selection, Usage, midnight};

pub const US: i64 = 1_000_000;
pub fn seconds(us: i64) -> f64 {
    us as f64 / 1e6
}
pub fn micros(t: f64) -> i64 {
    (t * 1e6).round_ties_even() as i64
}
pub fn stamp(s: &str) -> Result<i64> {
    Ok(DateTime::parse_from_rfc3339(s)?.timestamp_micros())
}
pub fn local(t: i64, tz: Tz) -> DateTime<Tz> {
    DateTime::from_timestamp_micros(t)
        .unwrap()
        .with_timezone(&tz)
}

#[derive(Clone, Copy, Debug)]
pub struct Span {
    pub start: i64,
    pub end: i64,
}
impl Span {
    pub fn day(day: NaiveDate, tz: Tz) -> Result<Self> {
        Ok(Self {
            start: midnight(tz, day)?.timestamp_micros(),
            end: midnight(tz, day.succ_opt().context("date overflow")?)?.timestamp_micros(),
        })
    }
    pub fn clip(self, other: Self) -> Self {
        Self {
            start: self.start.max(other.start),
            end: self.end.min(other.end),
        }
    }
    pub fn fraction(self, t: i64) -> f64 {
        (t - self.start) as f64 / (self.end - self.start).max(1) as f64
    }
    // Reference meter marks convert each endpoint to Unix seconds before
    // subtraction. Keep integer timestamps for membership and identity.
    pub fn meter_fraction(self, at: i64) -> f64 {
        (seconds(at) - seconds(self.start))
            / (seconds(self.end) - seconds(self.start)).max(0.000001)
    }
    pub fn contains(self, t: i64) -> bool {
        (self.start..self.end).contains(&t)
    }
}

pub struct Calendar {
    pub first: NaiveDate,
    pub last: NaiveDate,
    pub latest: NaiveDate,
    pub bounds: Span,
    pub tz: Tz,
}

impl Calendar {
    pub fn new(db: &Connection, s: &Selection, usage: &Usage, account: &Account) -> Result<Self> {
        let tz = s.timezone;
        let low = s.start_us.unwrap_or(i64::MIN);
        let high = s.end_us.unwrap_or(i64::MAX);
        let mut first = None;
        let mut last = None;
        let mut include = |t: i64| {
            if (low..high).contains(&t) {
                first = Some(first.unwrap_or(t).min(t));
                last = Some(last.unwrap_or(t).max(t));
            }
        };
        let mut points = account.points(seconds(low), seconds(high));
        if let Some(p) = points.next() {
            include(micros(p.t));
        }
        if let Some(p) = points.last() {
            include(micros(p.t));
        }
        for &(t, _) in account.balances() {
            include(micros(t));
        }
        let latest_capture = last;
        if s.start_us.is_none() {
            // All-time extent is account-wide, even for a filtered calendar.
            for order in ["asc", "desc"] {
                let sql = format!(
                    "select timestamp_us from ledger_usage_events e
                 join ledger_generations g using(generation_id) where g.status='trusted'
                 order by e.timestamp_us {order} limit 1"
                );
                if let Some(t) = db.query_row(&sql, [], |r| r.get(0)).optional()? {
                    first = Some(first.unwrap_or(t).min(t));
                    last = Some(last.unwrap_or(t).max(t));
                }
            }
        }
        let start = s.start_us.or(first).unwrap_or(s.now.timestamp_micros());
        let end = s.end_us.unwrap_or(last.unwrap_or(start).saturating_add(1));
        let date = |t| {
            DateTime::<Utc>::from_timestamp_micros(t)
                .map(|v| v.with_timezone(&tz).date_naive())
                .context("invalid calendar timestamp")
        };
        let first = date(start)?;
        let last = date((end - 1).max(start))?;
        // Avoid allocating millions of command URLs for corrupt or extreme dates.
        ensure!(
            first <= last && (last - first).num_days() < 36600,
            "unsupported breakdown calendar span"
        );
        let latest = usage
            .days
            .keys()
            .next_back()
            .copied()
            .max(latest_capture.map(date).transpose()?)
            .unwrap_or(s.today)
            .clamp(first, last);
        Ok(Self {
            first,
            last,
            latest,
            tz,
            bounds: Span { start, end },
        })
    }

    pub fn window(&self, daily: bool, day: NaiveDate) -> (NaiveDate, NaiveDate) {
        if daily {
            (self.first, self.last)
        } else {
            ((day - Days::new(6)).max(self.first), day)
        }
    }

    pub fn buckets(&self, daily: bool, day: NaiveDate) -> Result<Vec<Bucket>> {
        let (first, last) = self.window(daily, day);
        let mut buckets = vec![];
        for day in first.iter_days().take_while(|&d| d <= last) {
            let span = Span::day(day, self.tz)?;
            if daily {
                let bounds = span.clip(self.bounds);
                if bounds.end > bounds.start {
                    buckets.push(Bucket {
                        day,
                        bounds,
                        slot: None,
                        key: day.to_string(),
                        label: day.to_string(),
                    });
                }
            } else {
                hours(&mut buckets, day, span, self.tz, self.bounds);
            }
        }
        Ok(buckets)
    }
}

pub struct Bucket {
    pub day: NaiveDate,
    pub bounds: Span,
    pub slot: Option<(u32, i32)>,
    pub key: String,
    pub label: String,
}

fn hours(out: &mut Vec<Bucket>, day: NaiveDate, span: Span, tz: Tz, domain: Span) {
    // Walk actual instants. A local floor can be nonexistent, and even
    // a repeated fractional hour needs its own offset and UTC key.
    let identity = |t| {
        let d = local(t, tz);
        (d.hour(), d.offset().fix().local_minus_utc())
    };
    let mut start = span.start;
    while start < span.end {
        let d = local(start, tz);
        let slot = identity(start);
        let next_hour = start + i64::from(3600 - d.minute() * 60 - d.second()) * US;
        let mut end = next_hour.min(span.end);
        if identity(end - US) != slot {
            let mut lo = start;
            let mut hi = end - US;
            while hi - lo > US {
                let mid = lo + ((hi - lo) / US / 2) * US;
                if identity(mid) == slot {
                    lo = mid
                } else {
                    hi = mid
                }
            }
            end = hi;
        }
        let bounds = Span { start, end }.clip(domain);
        if bounds.start < bounds.end {
            out.push(Bucket {
                day,
                bounds,
                slot: Some(slot),
                key: d.to_utc().to_rfc3339_opts(SecondsFormat::Secs, false),
                label: d.format("%H:%M %z").to_string(),
            });
        }
        start = end;
    }
}

#[test]
fn subpixel_meter_uses_unix_seconds_before_scoping() {
    let start = 1_794_891_600 * US;
    let axis = Span {
        start,
        end: start + 30 * 86_400 * US,
    };
    let x = axis.meter_fraction(start + 85_271_400_000) * 720.;
    assert_eq!(format!("{x:.3}"), "23.687");
}
