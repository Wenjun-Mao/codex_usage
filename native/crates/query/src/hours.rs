//! Local clock buckets for a day bounded by two resolved local midnights.
use chrono::{DateTime, Offset, Timelike};
use chrono_tz::Tz;

const SECOND: i64 = 1_000_000;

pub struct CivilHour {
    pub local: DateTime<Tz>,
    pub slot: (u32, i32),
    pub end_us: i64,
}

/// Walk the half-open interval of representable instants. A transition can
/// split a clock hour. Its two offset-qualified parts need not be adjacent.
pub fn civil_hours(mut start_us: i64, end_us: i64, tz: Tz) -> impl Iterator<Item = CivilHour> {
    let local = move |us| {
        DateTime::from_timestamp_micros(us)
            .expect("resolved midnight")
            .with_timezone(&tz)
    };
    let key = |t: DateTime<Tz>| (t.hour(), t.offset().fix().local_minus_utc());
    std::iter::from_fn(move || {
        if start_us >= end_us {
            return None;
        }
        let t = local(start_us);
        let slot = key(t);
        let next = start_us - start_us.rem_euclid(SECOND)
            + i64::from(3600 - t.minute() * 60 - t.second()) * SECOND;
        let mut end = end_us.min(next);
        if key(local(end - 1)) != slot {
            let mut lo = start_us;
            let mut hi = end - 1;
            while hi - lo > 1 {
                let mid = lo + (hi - lo) / 2;
                if key(local(mid)) == slot {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            end = hi;
        }
        start_us = end;
        Some(CivilHour {
            local: t,
            slot,
            end_us: end,
        })
    })
}
