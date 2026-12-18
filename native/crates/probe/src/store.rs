use crate::model::Observation;
use anyhow::{Result, ensure};
use chrono::DateTime;
use flate2::{Compression, Decompress, FlushDecompress, Status, write::ZlibEncoder};
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::{BTreeSet, HashMap};

fn generation(db: &Connection) -> Result<Option<i64>> {
    Ok(db
        .prepare_cached("select quota_generation from dashboard_preparation_state")?
        .query_row([], |r| r.get(0))
        .optional()?)
}

// Refine only the exact receipt just written by the trigger. Never move the
// invalidation bound forward if a receipt is absent, malformed or ambiguous.
fn certify(db: &Connection, before: Option<i64>, start: Option<f64>) -> Result<()> {
    if let (Some(g), Some(t)) = (before.and_then(|n| n.checked_add(1)), start) {
        db.prepare_cached("update dashboard_preparation_quota_changes set start=?
            where generation=? and generation=(select quota_generation from dashboard_preparation_state)")?
            .execute((t,g))?;
    }
    Ok(())
}

fn origin(
    db: &Connection,
    key: &str,
    source: &str,
    label: &str,
    existing: bool,
    fresh_start: Option<f64>,
) -> Result<()> {
    let tracked = existing || fresh_start.is_some();
    let before = if tracked { generation(db)? } else { None };
    let inserted = db
        .prepare_cached("insert or ignore into quota_provenance values (?,?,?)")?
        .execute((key, source, label))?;
    if inserted == 1 && tracked {
        if existing
            && db
                .prepare_cached(
                    "select 1 from quota_provenance where observation_key=?
                and provenance=? and source_key<>? limit 1",
                )?
                .exists((key, label, source))?
        {
            // A second source of an already present label doesn't change the
            // distinct labels projected onto any observation.
            certify(db, before, Some(1e300))?;
        } else if !existing {
            certify(db, before, fresh_start)?;
        }
    }
    Ok(())
}

pub fn plain(db: &Connection, source: &str, point: &Observation, label: &str) -> Result<()> {
    let key = point.key(false);
    let written = db
        .prepare_cached(
            "insert into quota_observations values
        (?1,?2,?2,1,?3,?4,?5,?6,?7,?8,?9,null) on conflict(observation_key) do nothing",
        )?
        .execute(params![
            key,
            point.timestamp,
            point.limit_id,
            point.slot,
            point.plan,
            point.used_percent,
            point.duration_minutes,
            point.resets_at,
            point.reset_credits
        ])?;
    origin(db, &key, source, label, written == 0, None)
}

pub fn synchronize(db: &Connection) -> Result<()> {
    {
        let mut stmt =
            db.prepare("select file_key, observation_json from quota_cache order by rowid")?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let point: Observation = serde_json::from_str(r.get_ref(1)?.as_str()?)
                .map_err(|_| anyhow::anyhow!("invalid cached quota observation"))?;
            ensure!(point.valid(), "invalid cached quota metadata");
            plain(db, r.get_ref(0)?.as_str()?, &point, "parsed")?;
        }
    }
    db.execute("delete from quota_cache", [])?;
    Ok(())
}

struct Group {
    key: String,
    point: Observation,
    times: BTreeSet<String>,
}

pub fn recovered(db: &Connection, source: &str, points: Vec<Observation>) -> Result<()> {
    // The first occurrence, not hash iteration, defines precedence on ties.
    let mut groups = Vec::<Group>::new();
    let mut indices = HashMap::new();
    for point in points {
        let key = point.key(true);
        let time = point.timestamp.clone();
        let i = *indices.entry(key.clone()).or_insert_with(|| {
            groups.push(Group {
                key,
                point,
                times: BTreeSet::new(),
            });
            groups.len() - 1
        });
        groups[i].times.insert(time);
    }
    for group in groups {
        merge(db, source, group)?;
    }
    Ok(())
}

fn decode(blob: &[u8], count: usize) -> Result<Vec<String>> {
    // UTC ISO timestamps from either writer fit in 32 bytes before JSON
    // framing. Check both expansion and the zlib checksum before merging.
    let limit = count.saturating_mul(40).min(128 * 1024 * 1024);
    let mut bytes = Vec::new();
    let mut decoder = Decompress::new(true);
    let mut chunk = [0_u8; 8192];
    loop {
        let offset = decoder.total_in() as usize;
        let before = decoder.total_out();
        let status = decoder.decompress(&blob[offset..], &mut chunk, FlushDecompress::None)?;
        ensure!(
            decoder.total_out() <= limit as u64,
            "oversized quota timestamp list"
        );
        let n = (decoder.total_out() - before) as usize;
        bytes.extend_from_slice(&chunk[..n]);
        if status == Status::StreamEnd {
            ensure!(
                decoder.total_in() == blob.len() as u64,
                "trailing quota blob data"
            );
            break;
        }
        ensure!(
            n > 0 || decoder.total_in() > offset as u64,
            "truncated quota timestamps"
        );
    }
    let times: Vec<String> = serde_json::from_slice(&bytes)?;
    ensure!(
        times.len() == count && count > 0 && times.windows(2).all(|w| w[0] < w[1]),
        "inconsistent quota timestamps"
    );
    Ok(times)
}

fn encode(times: &BTreeSet<String>) -> Result<Vec<u8>> {
    let mut out = ZlibEncoder::new(Vec::new(), Compression::default());
    serde_json::to_writer(&mut out, times)?;
    Ok(out.finish()?)
}

fn merge(db: &Connection, source: &str, group: Group) -> Result<()> {
    let Group {
        key,
        point,
        mut times,
    } = group;
    let prior = db
        .prepare_cached(
            "select timestamps_blob,timestamp,last_timestamp,sample_count
         from quota_observations where observation_key=?",
        )?
        .query_row([&key], |r| {
            Ok((
                r.get::<_, Vec<u8>>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })
        .optional()?;
    let existing = prior.is_some();
    let mut stable = true;
    let mut previous = vec![];
    if let Some((blob, start, end, count)) = prior {
        previous = decode(&blob, count.try_into()?)?;
        ensure!(
            previous.first() == Some(&start) && previous.last() == Some(&end),
            "inconsistent quota bounds"
        );
        times.retain(|s| previous.binary_search(s).is_err());
        if times.is_empty() {
            return origin(db, &key, source, "recovered", true, None);
        }
        stable = times.first() > Some(&start);
    }

    let earliest = if stable {
        times.iter().try_fold(f64::INFINITY, |min, t| {
            let parsed = DateTime::parse_from_rfc3339(t).ok()?;
            Some(min.min(parsed.timestamp_micros() as f64 / 1e6 - 1.0))
        })
    } else {
        None
    };
    times.extend(previous);
    let blob = encode(&times)?;
    let before = generation(db)?;
    let written = db
        .prepare_cached(
            "insert into quota_observations values (?,?,?,?,?,?,?,?,?,?,?,?)
        on conflict(observation_key) do update set timestamp=excluded.timestamp,
        last_timestamp=excluded.last_timestamp,sample_count=excluded.sample_count,
        timestamps_blob=excluded.timestamps_blob",
        )?
        .execute(params![
            key,
            times.first(),
            times.last(),
            i64::try_from(times.len())?,
            point.limit_id,
            point.slot,
            point.plan,
            point.used_percent,
            point.duration_minutes,
            point.resets_at,
            point.reset_credits,
            blob
        ])?;
    if written == 1 {
        certify(db, before, earliest)?;
    }
    origin(db, &key, source, "recovered", existing, earliest)
}

#[cfg(test)]
#[test]
fn incomplete_zlib_checksum_is_not_a_valid_prior() -> Result<()> {
    let blob = encode(&BTreeSet::from(["2026-09-21T00:00:00+00:00".to_owned()]))?;
    assert_eq!(decode(&blob, 1)?.len(), 1);
    assert!(decode(&blob[..blob.len() - 1], 1).is_err());
    Ok(())
}
