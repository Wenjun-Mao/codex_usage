//! Independent UTC sampling, not local-hour arithmetic. Verify every 2026
//! offset change between successive UTC midnights in the pinned timezone data.
use chrono::{DateTime, Offset, Timelike, Utc};
use chrono_tz::{TZ_VARIANTS, Tz};
use usage_query::civil_hours;

const MINUTE: i64 = 60_000_000;
const DAY: i64 = 1440 * MINUTE;

fn stamp(us: i64, tz: Tz) -> (u32, i32) {
    let at = DateTime::from_timestamp_micros(us)
        .unwrap()
        .with_timezone(&tz);
    (at.hour(), at.offset().fix().local_minus_utc())
}

#[test]
fn every_zone_clock_change_agrees_with_minute_samples_and_exact_boundaries() {
    let jan = "2026-01-01T00:00:00Z"
        .parse::<DateTime<Utc>>()
        .unwrap()
        .timestamp_micros();
    let mut changes = 0;
    for zone in TZ_VARIANTS {
        for d in 0..365 {
            let start = jan + d * DAY;
            if stamp(start - 1, zone).1 == stamp(start + DAY - 1, zone).1 {
                continue;
            }
            changes += 1;
            let mut previous = None;
            let mut expected = Vec::new();
            for m in 0..1440 {
                let us = start + m * MINUTE;
                let key = stamp(us, zone);
                if previous != Some(key) {
                    expected.push((us, key));
                    previous = Some(key);
                }
            }
            let actual = civil_hours(start, start + DAY, zone)
                .take(30)
                .map(|h| {
                    assert_eq!(stamp(h.end_us - 1, zone), h.slot, "{zone} {d}");
                    if h.end_us != start + DAY {
                        assert_ne!(stamp(h.end_us, zone), h.slot, "{zone} {d}");
                    }
                    (h.local.timestamp_micros(), h.slot)
                })
                .collect::<Vec<_>>();
            assert_eq!(actual, expected, "{zone} day {d}");
        }
    }
    assert!(changes > 300);
}

#[test]
fn clipped_hours_do_not_drop_or_round_a_single_microsecond() {
    let tz = chrono_tz::America::Toronto;
    let end = "2026-11-01T06:00:00Z"
        .parse::<DateTime<Utc>>()
        .unwrap()
        .timestamp_micros();
    let buckets = civil_hours(end - 1, end + 1, tz)
        .take(3)
        .map(|h| (h.slot, h.end_us))
        .collect::<Vec<_>>();
    assert_eq!(buckets, [((1, -14400), end), ((1, -18000), end + 1)]);
    assert_eq!(civil_hours(end, end, tz).count(), 0);
}
