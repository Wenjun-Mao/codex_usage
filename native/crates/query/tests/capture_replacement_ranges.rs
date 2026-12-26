use serde_json::json;
use usage_query::Selection;

fn bounds(range: &str, timezone: &str, now: &str) -> (Option<i64>, Option<i64>) {
    let q = serde_json::from_value(json!({"range":[range]})).unwrap();
    let s = Selection::parse(&q, &json!({"timezone":timezone}), now.parse().unwrap()).unwrap();
    (s.start_us, s.end_us)
}

#[test]
fn utc_presets_use_half_open_microsecond_intervals() {
    let now = "2026-08-03T12:00:00Z";
    for (range, start, end) in [
        ("today", 1_785_715_200_000_000, 1_785_801_600_000_000),
        ("yesterday", 1_785_628_800_000_000, 1_785_715_200_000_000),
        ("7d", 1_785_196_800_000_000, 1_785_801_600_000_000),
        ("30d", 1_783_209_600_000_000, 1_785_801_600_000_000),
        ("month", 1_785_542_400_000_000, 1_788_220_800_000_000),
    ] {
        assert_eq!(
            bounds(range, "UTC", now),
            (Some(start), Some(end)),
            "{range}"
        );
    }
    assert_eq!(bounds("all", "UTC", now), (None, None));
}

#[test]
fn toronto_midnights_track_both_dst_changes() {
    let zone = "America/Toronto";
    assert_eq!(
        bounds("today", zone, "2026-03-08T12:00:00-04:00"),
        (Some(1_772_946_000_000_000), Some(1_773_028_800_000_000))
    );
    assert_eq!(
        bounds("today", zone, "2026-11-01T12:00:00-05:00"),
        (Some(1_793_505_600_000_000), Some(1_793_595_600_000_000))
    );
}
