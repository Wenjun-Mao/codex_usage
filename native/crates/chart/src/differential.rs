//! Independent, deliberately simple batch oracles for the calendar and
//! reduction contracts. Small synthetic inputs only.
use super::{
    calendar::{Calendar, Span, US, local, stamp},
    reduction::{Reduction, Sample},
};
use anyhow::Result;
use chrono::{Offset, Timelike};
use std::collections::{BTreeMap, BTreeSet};

#[test]
fn hourly_keys_match_utc_second_walk() -> Result<()> {
    for (zone, date) in [
        ("America/Toronto", "2026-03-08"),
        ("America/Toronto", "2026-11-01"),
        ("Australia/Lord_Howe", "2026-04-05"),
        ("Australia/Lord_Howe", "2026-10-04"),
        ("Pacific/Chatham", "2026-04-05"),
        ("Pacific/Chatham", "2026-09-27"),
        ("Asia/Kathmandu", "2026-12-01"),
    ] {
        let tz = zone.parse()?;
        let day = date.parse()?;
        let bounds = Span::day(day, tz)?;
        let cal = Calendar {
            first: day,
            last: day,
            latest: day,
            bounds,
            tz,
        };
        let mut expected = vec![];
        let mut prior = None;
        for t in (bounds.start..bounds.end).step_by(US as usize) {
            let d = local(t, tz);
            let key = (d.hour(), d.offset().fix().local_minus_utc());
            if Some(key) != prior {
                expected.push((t, Some(key)));
                prior = Some(key);
            }
        }
        let buckets = cal.buckets(false, day)?;
        let actual = buckets
            .iter()
            .map(|b| (b.bounds.start, b.slot))
            .collect::<Vec<_>>();
        assert_eq!(actual, expected, "{zone} {date}");
        for (i, b) in buckets.iter().enumerate() {
            assert_eq!(stamp(&b.key)?, b.bounds.start);
            assert_eq!(
                b.bounds.end,
                buckets.get(i + 1).map_or(bounds.end, |b| b.bounds.start)
            );
        }
    }
    Ok(())
}

fn batch(rows: &[Sample<usize>], input: Vec<usize>, index: impl Fn(i64) -> i64) -> Vec<usize> {
    let mut grouped = BTreeMap::<_, Vec<_>>::new();
    let mut result = Vec::new();
    let mut seen = BTreeSet::new();
    // The reference keeps first insertion order among equal timestamps.
    let mut insert = |i| {
        if seen.insert(i) {
            result.push(i);
        }
    };
    for i in input {
        if rows[i].boundary {
            insert(i);
        }
        grouped.entry(index(rows[i].at)).or_default().push(i);
    }
    for items in grouped.values() {
        insert(items[0]);
        insert(*items.last().unwrap());
        let values = items.iter().filter(|&&i| rows[i].value.is_some());
        if let Some(&i) = values.clone().min_by_key(|&&i| rows[i].value) {
            insert(i);
            insert(
                *values
                    .min_by_key(|&&i| std::cmp::Reverse(rows[i].value))
                    .unwrap(),
            );
        }
    }
    result.sort_by_key(|&i| rows[i].at);
    result
}

#[test]
fn streaming_bins_match_two_stage_batch_and_preserve_boundaries() -> Result<()> {
    let day = 86400 * US;
    let span = Span {
        start: 0,
        end: 12 * day,
    };
    for period in [0, 1, 71] {
        let mut r = Reduction::new(chrono_tz::UTC, span);
        let mut rows = vec![];
        let breaks = |_: usize, j: usize| period != 0 && j.is_multiple_of(period);
        for i in 0..2400 {
            let point = Sample {
                point: i,
                order: 0,
                at: (i / 2) as i64 * span.end / 1200,
                boundary: false,
                conflict: i % 137 == 17,
                value: (i % 101 != 1).then_some((i * 97 % 113) as i128),
            };
            r.push(point, breaks)?;
            rows.push(point);
        }
        for i in 1..rows.len() {
            if breaks(i - 1, i) {
                rows[i - 1].boundary = true;
                rows[i].boundary = true;
            }
        }
        let daily = batch(&rows, (0..rows.len()).collect(), |t| t / (3600 * US));
        let valid = daily
            .into_iter()
            .filter(|&i| !rows[i].conflict && rows[i].value.is_some())
            .collect();
        let expected = batch(&rows, valid, |t| {
            let seconds = t as f64 / 1e6;
            (seconds / (12. * 86400.) * 180.).floor() as i64
        });
        // Independently recorded with the two calls to the frozen
        // breakdown_display.reduce_points on this sequence.
        assert_eq!(
            expected.len(),
            match period {
                0 => 556,
                1 => 2358,
                _ => 607,
            }
        );
        let actual = r.finish()?;
        assert_eq!(actual.len(), expected.len());
        assert!(actual.iter().map(|p| p.point).eq(expected));
        assert!(actual.iter().all(|p| p.boundary == rows[p.point].boundary));
        if period == 0 {
            assert!(actual.len() <= 720);
        }
        if period == 1 {
            assert!(actual.len() > 720);
        }
    }
    Ok(())
}
