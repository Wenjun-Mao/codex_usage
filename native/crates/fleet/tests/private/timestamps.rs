use super::*;

const AT_US: i64 = 1_793_973_600_000_000;
const FUTURE: &str = "2039-01-01T00:00:00.000003Z";
const EXACT: i64 = 2_177_452_800_000_003;

fn reject(case: &Case, data: &Value) -> Result<()> {
    fs::write(case.input(1), data.to_string())?;
    let name = &case.peers[1];
    for result in [
        merge_private(&case.state, &case.stage, name, None),
        case.all(),
    ] {
        assert_eq!(
            format!("{:#}", result.unwrap_err()),
            "private fleet merge refused"
        );
    }
    case.clean()
}

#[test]
fn bad_last_event_publishes_neither_peer_nor_partial_combination() -> Result<()> {
    let case = Case::new()?;
    let original = fs::read(&case.mac)?;
    let mut data = peer(&case.peers[1]);
    let tables = &mut data["tables"];
    tables["generation"][0][4] = json!(2);
    let mut last = tables["usage"][0].clone();
    last[1] = json!(1);
    tables["usage"].as_array_mut().unwrap().push(last);
    for (stamp, us) in [
        (AT, AT_US + 1),
        ("2026-11-06", 1_793_923_200_000_000),
        ("2026-11-06T14:00:00", AT_US),
        ("2026-11-06 14:00:00Z", AT_US),
        ("2026-02-29T14:00:00Z", AT_US),
        ("2026-11-06T13:59:60Z", AT_US),
        ("0000-01-01T00:00:00Z", -62_167_219_200_000_000),
        ("0001-01-01T00:00:00+00:01", -62_135_596_860_000_000),
        ("9999-12-31T23:59:00-00:01", 253_402_300_800_000_000),
        ("2026-11-06T14:00:00.123456999Z", AT_US + 123_457),
        ("2026-11-06T14:00:00.1234567890Z", AT_US + 123_456),
        ("2026-11-06T14:00:00.1234567890+00:00", AT_US + 123_456),
        (FUTURE, EXACT - 1),
    ] {
        data["tables"]["usage"][1][2] = json!(stamp);
        data["tables"]["usage"][1][3] = json!(us);
        reject(&case, &data)?;
    }
    assert_eq!(fs::read(&case.mac)?, original);
    data["tables"]["usage"][1][3] = json!(EXACT);
    fs::write(case.input(1), data.to_string())?;
    case.all()?;
    Ok(())
}

#[test]
fn offset_and_fraction_use_the_readers_integer_microseconds() -> Result<()> {
    for (stamp, us) in [
        ("2026-11-06T08:30:00.123456999-05:30", AT_US + 123_456),
        ("1969-12-31T23:59:59.999999999Z", -1),
        ("0001-01-01T00:00:00Z", -62_135_596_800_000_000),
        ("9999-12-31T23:59:59.999999Z", 253_402_300_799_999_999),
    ] {
        let case = Case::new()?;
        let name = &case.peers[1];
        let mut data = peer(name);
        data["tables"]["usage"][0][2] = json!(stamp);
        data["tables"]["usage"][0][3] = json!(us);
        fs::write(case.input(1), data.to_string())?;
        merge_private(&case.state, &case.stage, name, None)?;
        let db = open_reader(&case.stage.join(name).join(LEDGER))?;
        let saved: (String, i64) = db.query_row(
            "select timestamp,timestamp_us from ledger_usage_events",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        assert_eq!(saved, (stamp.to_owned(), us));
    }
    Ok(())
}

#[test]
fn image_accepts_only_the_two_writer_conversions() -> Result<()> {
    let case = Case::new()?;
    let mut data = peer(&case.peers[1]);
    data["tables"]["image"][0][3] = json!(AT_US + 1);
    reject(&case, &data)?;
    data["tables"]["image"][0][2] = json!(FUTURE);
    data["tables"]["image"][0][3] = json!(EXACT + 1);
    reject(&case, &data)?;
    // signals::images stores the legacy float round trip, unlike legacy::images
    // which checks integer microseconds. This instant distinguishes them.
    data["tables"]["image"][0][3] = json!(EXACT - 1);
    fs::write(case.input(1), data.to_string())?;
    case.all()?;
    data["tables"]["image"][0][3] = json!(EXACT);
    fs::write(case.input(1), data.to_string())?;
    merge_private(&case.state, &case.stage, &case.peers[1], None)?;
    Ok(())
}

#[test]
fn excluded_timing_can_disagree_but_cannot_change_the_event_clock() -> Result<()> {
    let case = Case::new()?;
    let mut data = peer(&case.peers[1]);
    let tables = &mut data["tables"];
    let mut fact = json!({
        "record_index":0, "response_id":"", "task_id":tables["usage"][0][4],
        "turn_id":"", "timestamp":"2026-11-06T14:00:01Z", "model":"gpt-5",
        "effort":"high", "cli_version":"1", "usage":[1,0,0,2,0,3],
        "start_ms":1, "end_ms":2, "min_item_ms":1, "item_count":1,
        "reason":"", "metric_version":1
    });
    tables["speed"] = json!([[5, 0, "", AT_US, fact.to_string(), hash("timing"), ""]]);
    reject(&case, &data)?;

    fact["reason"] = json!("trusted_event_mismatch");
    let speed = &mut data["tables"]["speed"][0];
    speed[4] = json!(fact.to_string());
    speed[6] = fact["reason"].clone();
    speed[3] = json!(AT_US + 1_000_000);
    reject(&case, &data)?;

    data["tables"]["speed"][0][3] = json!(AT_US);
    fs::write(case.input(1), data.to_string())?;
    case.all()?;
    Ok(())
}
