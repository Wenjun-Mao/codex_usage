use anyhow::Result;
use flate2::read::ZlibDecoder;
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};
use usage_ledger::{open_writer, revision};
use usage_probe::{QuotaCache, cache_event, diagnostics, recover};

fn event(second: u8, used: u8) -> Value {
    json!({"type":"event_msg","timestamp":format!("2026-09-21T00:00:{second:02}Z"),
        "payload":{"type":"token_count","prompt":"PRIVATE","rate_limits":{"plan_type":"pro",
        "primary":{"used_percent":used,"window_minutes":10080,"resets_at":2000000000}}}})
}

fn register(db: &Connection, path: &Path, key: &str) -> Result<()> {
    let m = path.metadata()?;
    let time = i64::try_from(m.modified()?.duration_since(UNIX_EPOCH)?.as_nanos())?;
    #[cfg(unix)]
    let (dev, ino) = {
        use std::os::unix::fs::MetadataExt;
        (m.dev().to_string(), m.ino().to_string())
    };
    #[cfg(not(unix))]
    let (dev, ino) = ("0", "0");
    db.execute("insert into ledger_sources values(null,?,?,?,'active',?,?,?,?,'now',null,0,0,'','')
        on conflict(source_key) do update set source_device=excluded.source_device,source_inode=excluded.source_inode,
        size_bytes=excluded.size_bytes,mtime_ns=excluded.mtime_ns",
        params![key,path.to_str(),path.parent().unwrap().to_str(),dev,ino,i64::try_from(m.len())?,time])?;
    Ok(())
}

fn number(db: &Connection, sql: &str) -> i64 {
    db.query_row(sql, [], |r| r.get(0)).unwrap()
}

fn report(db: &Connection) -> Result<Value> {
    Ok(serde_json::from_str(
        diagnostics(db)?["text"].as_str().unwrap(),
    )?)
}

#[test]
fn interleave_then_backfill_a_legacy_blob() -> Result<()> {
    let root = tempfile::tempdir()?;
    let home = root.path();
    let path = home.join("source");
    let mut db = open_writer(&home.join("ledger"))?;
    // Python zlib.compress(json.dumps(...)) for seconds 0 and 2.
    db.execute_batch("insert into quota_observations values(
        'recovered:5eafe76e71128764e0d4864b7d48f3e25e486a4002b760b077d196dad8a58d0d',
        '2026-09-21T00:00:00+00:00','2026-09-21T00:00:02+00:00',2,
        'codex','primary','pro',31.0,10080,2000000000,null,
        x'789c8b5632323032d335b0d435320c3130b002236d30a9a4a38045d2082a190b0054bb0b89');
        insert into quota_provenance select observation_key,'source','recovered' from quota_observations;")?;
    fs::write(&path, event(1, 31).to_string())?;
    register(&db, &path, "source")?;
    recover(&mut db, home)?;
    let latest =
        "select start from dashboard_preparation_quota_changes order by generation desc limit 1";
    let start: f64 = db.query_row(latest, [], |r| r.get(0))?;
    assert_eq!(
        start,
        chrono::DateTime::parse_from_rfc3339("2026-09-21T00:00:00Z")?.timestamp() as f64
    );
    let mut earlier = event(0, 31);
    earlier["timestamp"] = "2026-09-20T23:59:59.999999Z".into();
    fs::write(&path, earlier.to_string())?;
    register(&db, &path, "source")?;
    recover(&mut db, home)?;
    let start: f64 = db.query_row(latest, [], |r| r.get(0))?;
    assert_eq!(start, -1e300);
    assert_eq!(
        number(&db, "select sample_count from quota_observations"),
        4
    );
    assert_eq!(number(&db, "select count(*) from quota_observations"), 1);
    Ok(())
}

#[test]
fn recovery_merges_unique_times_and_origins_incrementally() -> Result<()> {
    let root = tempfile::tempdir()?;
    let home = root.path();
    let path = home.join("source");
    let ledger = home.join("ledger");
    let mut db = open_writer(&ledger)?;
    let rev = revision(&db)?;
    let mut file = fs::File::create(&path)?;
    for i in (0..40).rev() {
        writeln!(file, "{}", event(i, 31))?;
    }
    writeln!(file, "{}", event(1, 31))?;
    register(&db, &path, "first")?;
    assert_eq!(report(&db)?["recovery"]["pending"], 1);
    recover(&mut db, home)?;
    assert_eq!(revision(&db)?, rev + 1);
    assert_eq!(number(&db, "select observations from quota_recovery"), 41);
    assert_eq!(
        number(&db, "select sample_count from quota_observations"),
        40
    );
    assert_eq!(
        number(
            &db,
            "select count(*) from dashboard_preparation_quota_changes where start>0"
        ),
        2
    );
    let generation = number(
        &db,
        "select quota_generation from dashboard_preparation_state",
    );
    drop(db);
    let mut db = open_writer(&ledger)?;
    recover(&mut db, home)?;
    assert_eq!(revision(&db)?, rev + 2);
    assert_eq!(
        number(
            &db,
            "select quota_generation from dashboard_preparation_state"
        ),
        generation
    );
    write!(file, "{}", event(40, 31))?;
    register(&db, &path, "first")?;
    recover(&mut db, home)?;
    let bound: f64 = db.query_row(
        "select start from dashboard_preparation_quota_changes order by generation desc limit 1",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(
        bound,
        chrono::DateTime::parse_from_rfc3339("2026-09-21T00:00:39Z")?.timestamp() as f64
    );
    let other = home.join("other");
    fs::write(&other, event(5, 31).to_string())?;
    register(&db, &other, "second")?;
    recover(&mut db, home)?;
    assert_eq!(number(&db, "select count(*) from quota_observations"), 1);
    assert_eq!(
        number(
            &db,
            "select count(*) from quota_provenance where provenance='recovered'"
        ),
        2
    );
    assert_eq!(
        number(
            &db,
            "select count(*) from dashboard_preparation_quota_changes where start=1e300"
        ),
        1
    );
    let (key, compressed): (String, Vec<u8>) = db.query_row(
        "select observation_key,timestamps_blob from quota_observations",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    assert_eq!(
        key,
        "recovered:5eafe76e71128764e0d4864b7d48f3e25e486a4002b760b077d196dad8a58d0d"
    );
    let times: Vec<String> = serde_json::from_reader(ZlibDecoder::new(compressed.as_slice()))?;
    assert_eq!(
        times,
        (0..41)
            .map(|i| format!("2026-09-21T00:00:{i:02}+00:00"))
            .collect::<Vec<_>>()
    );
    Ok(())
}

#[test]
fn boundary_fragments_do_not_count_and_interiors_are_parsed_only() -> Result<()> {
    let root = tempfile::tempdir()?;
    let home = root.path();
    let path = home.join("source");
    let mut db = open_writer(&home.join("ledger"))?;
    let middle = event(1, 32);
    let rows = format!(
        "{}\n{}\n{}\n{}{}\n{}\n{{",
        event(0, 31),
        "x".repeat(80000),
        middle,
        "x".repeat(80000),
        event(3, 99),
        event(2, 33)
    );
    fs::write(&path, rows)?;
    register(&db, &path, "file")?;
    let mut cache = QuotaCache::default();
    cache.observe(&middle);
    cache.observe(&middle);
    let tx = db.transaction()?;
    cache.stage(&tx, "file")?;
    assert_eq!(
        number(
            &tx,
            "select count(*) from quota_cache where observation_json not like '%PRIVATE%'"
        ),
        1
    );
    tx.commit()?;
    recover(&mut db, home)?;
    assert_eq!(number(&db, "select count(*) from quota_cache"), 0);
    assert_eq!(number(&db, "select bytes_read from quota_recovery"), 131072);
    assert_eq!(number(&db, "select observations from quota_recovery"), 2);
    assert_eq!(number(&db, "select count(*) from quota_observations"), 3);
    assert_eq!(
        number(
            &db,
            "select used_percent=32 and timestamps_blob is null from quota_observations
        join quota_provenance using(observation_key) where provenance='parsed'"
        ),
        1
    );
    assert_eq!(
        number(
            &db,
            "select count(*) from quota_observations where used_percent=99"
        ),
        0
    );
    let status = report(&db)?;
    assert_eq!(status["probe"]["probe_status"], "unavailable");
    assert_eq!(status["coverage_complete"], false);
    assert_eq!(status["recovery"]["complete"], 1);
    Ok(())
}

#[test]
fn newest_first_backfill_has_a_hard_budget() -> Result<()> {
    let root = tempfile::tempdir()?;
    let home = root.path();
    let mut db = open_writer(&home.join("ledger"))?;
    for i in 0..66 {
        let path = home.join(format!("file-{i}"));
        let f = fs::File::create(&path)?;
        f.set_len(131073)?;
        f.set_modified(UNIX_EPOCH + Duration::from_secs(1700000000 + i))?;
        register(&db, &path, &format!("key-{i}"))?;
    }
    recover(&mut db, home)?;
    assert_eq!(
        number(&db, "select sum(bytes_read) from quota_recovery"),
        8 * 1024 * 1024
    );
    assert_eq!(
        number(
            &db,
            "select count(*) from quota_recovery where source_key in ('key-0','key-1')"
        ),
        0
    );
    assert_eq!(report(&db)?["recovery"]["pending"], 2);
    recover(&mut db, home)?;
    assert_eq!(report(&db)?["recovery"]["complete"], 66);
    Ok(())
}

#[test]
fn unavailable_and_replaced_files_are_not_successful_reads() -> Result<()> {
    let root = tempfile::tempdir()?;
    let home = root.path();
    let mut db = open_writer(&home.join("ledger"))?;
    let path = home.join("source");
    fs::write(&path, event(1, 31).to_string())?;
    register(&db, &path, "source")?;
    db.execute("update ledger_sources set source_inode='wrong'", [])?;
    recover(&mut db, home)?;
    assert_eq!(report(&db)?["recovery"]["unavailable"], 1);
    assert_eq!(number(&db, "select count(*) from quota_observations"), 0);
    db.execute(
        "update ledger_sources set source_inode='0',source_device='0'",
        [],
    )?;
    recover(&mut db, home)?;
    assert_eq!(number(&db, "select count(*) from quota_observations"), 1);
    fs::write(&path, format!("{}\n", event(2, 32)))?;
    register(&db, &path, "source")?;
    fs::remove_file(&path)?;
    recover(&mut db, home)?;
    assert_eq!(report(&db)?["recovery"]["unavailable"], 1);
    assert_eq!(number(&db, "select count(*) from quota_observations"), 1);
    Ok(())
}

#[test]
fn failed_publication_preserves_staging_and_revision() -> Result<()> {
    let root = tempfile::tempdir()?;
    let home = root.path();
    let mut db = open_writer(&home.join("ledger"))?;
    cache_event(&db, "first", &event(0, 31))?;
    cache_event(&db, "other", &event(0, 31))?;
    let rev = revision(&db)?;
    db.execute_batch(
        "create temp trigger abort_publication before update on ledger_meta
        when new.key='ledger_revision' begin select raise(abort,'synthetic'); end",
    )?;
    assert!(recover(&mut db, home).is_err());
    assert_eq!(revision(&db)?, rev);
    assert_eq!(number(&db, "select count(*) from quota_cache"), 2);
    assert_eq!(number(&db, "select count(*) from quota_observations"), 0);
    db.execute_batch("drop trigger abort_publication")?;
    recover(&mut db, home)?;
    assert_eq!(number(&db, "select count(*) from quota_observations"), 1);
    assert_eq!(number(&db, "select count(*) from quota_provenance"), 2);
    Ok(())
}
