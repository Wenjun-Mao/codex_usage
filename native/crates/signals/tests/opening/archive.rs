use super::*;
use std::{
    fs,
    io::{BufRead, BufReader, BufWriter, Write},
    path::Path,
};
use usage_signals::ArchiveTiming;

fn key() -> String {
    format!("codex-usage:page:{PAGE}")
}
fn generation(f: &Fixture) -> i64 {
    f.db.query_row(
        "SELECT generation_id FROM ledger_generations JOIN ledger_sources USING(source_id)
        WHERE status='trusted' AND source_key=?",
        [key()],
        |r| r.get(0),
    )
    .unwrap()
}
fn start(f: &Fixture, path: &Path) -> ArchiveTiming {
    let state: Value =
        f.db.query_row(
            "SELECT state_json FROM parser_checkpoints WHERE file_key=?",
            [key()],
            |r| r.get(0),
        )
        .unwrap();
    ArchiveTiming::new(
        &f.home,
        path.file_stem().unwrap().to_str().unwrap(),
        state["history_boundary_digest"].as_str().unwrap(),
        state["root_metadata"]["history_base"].clone(),
        state["history_opening_usage"].clone(),
        TASK,
        path.metadata().unwrap().len(),
    )
    .unwrap()
}

fn add_tool(path: &Path, size: usize) {
    append(
        path,
        &[
            json!({"type":"response_item","timestamp":"2026-10-08T12:00:31Z",
        "ordinal":15,"payload":{"type":"custom_tool_call_output","call_id":"synthetic",
            "output":format!("PRIVATE{}\u{1f33f}","x".repeat(size))}}),
        ],
    );
}

fn materialize(f: &mut Fixture, timing: ArchiveTiming) {
    let id = generation(f);
    let rev = f.revision();
    let tx = f.db.transaction().unwrap();
    timing.publish(&tx, &key(), id).unwrap();
    tx.commit().unwrap();
    assert_eq!(f.revision(), rev);
}

fn published(f: &Fixture) -> Vec<String> {
    let id = generation(f);
    f.db.prepare(
        "SELECT evidence_json||'|'||signature FROM ledger_speed_facts
        WHERE generation_id=? ORDER BY record_index",
    )
    .unwrap()
    .query_map([id], |r| r.get(0))
    .unwrap()
    .collect::<rusqlite::Result<_>>()
    .unwrap()
}

#[test]
fn same_pass_matches_normal_recovery_and_resumes_without_rescanning() {
    for growth in [0, 100_000] {
        let mut f = Fixture::new();
        let path = paginated(&mut f, true);
        add_tool(&path, 90_000);
        f.language();
        bind(&f, false);
        let bytes = fs::read(&path).unwrap();
        let mut timing = start(&f, &path);
        timing.observe(&bytes[..65_536]).unwrap();
        timing.observe(&bytes[65_536..]).unwrap();
        let old = bytes.len();
        let mut next = numbered(2, 16);
        next[3]["payload"]["content"] = json!([{"text":"x".repeat(growth)}]);
        append(&path, &next);
        f.language();
        bind(&f, false);
        let all = fs::read(&path).unwrap();
        timing
            .extend_size(all.len() as u64, &bytes[old - 65_536..])
            .unwrap();
        timing.observe(&all[old..]).unwrap();
        let mut duplicate = start(&f, &path);
        duplicate.observe(&all).unwrap();
        let mut reference = Fixture::new();
        let other = paginated(&mut reference, true);
        add_tool(&other, 90_000);
        append(&other, &next);
        reference.language();
        bind(&reference, false);
        reference.recover();
        f.db.execute(
            "INSERT INTO speed_cache_facts VALUES (?,100,'invalid',0,0,1)",
            [key()],
        )
        .unwrap();
        f.db.execute(
            "INSERT INTO speed_cache_uncertain_tools VALUES (?,'turn-2')",
            [key()],
        )
        .unwrap();
        materialize(&mut f, timing);
        assert_eq!(published(&f), published(&reference));
        assert_eq!(published(&f).len(), 2);
        assert!(published(&f)[0].contains("tool_execution_overlap"));
        assert_eq!(f.scalar::<i64>("SELECT count(*) FROM speed_cache_facts"), 2);
        let id = generation(&f);
        let tx = f.db.transaction().unwrap();
        assert!(duplicate.publish(&tx, &key(), id).is_err());
        tx.rollback().unwrap();
        f.reopen();
        assert_eq!(f.recover()["sources"], 1); // only the unvisited base
        assert_eq!(f.recover()["source_opens"], 0);
        append(&path, &numbered(3, 22));
        let stats = f.capture();
        assert!(stats["source_bytes"].as_u64().unwrap() < 640 * 1024);
        assert_eq!(published(&f).len(), 3);
        assert_eq!(
            f.scalar::<i64>("SELECT count(*) FROM ledger_speed_facts WHERE reason=''"),
            3
        );
        f.ensure_private();
    }
}

#[test]
fn refuses_unbound_cursor_stream_or_usage_without_partial_publication() {
    let mut f = Fixture::new();
    let path = paginated(&mut f, false);
    bind(&f, false);
    let bytes = fs::read(&path).unwrap();
    let id = generation(&f);
    let mut outside = start(&f, &path);
    outside.observe(&bytes).unwrap();
    assert!(outside.publish(&f.db, &key(), id).is_err());
    for mutation in [
        "UPDATE ledger_usage_events SET timestamp_us=timestamp_us+1",
        "UPDATE ledger_usage_events SET cached_input_tokens=cached_input_tokens+1",
        "UPDATE ledger_usage_events SET turn_id='changed'",
        "UPDATE ledger_usage_events SET parent_task_id='changed'",
        "UPDATE ledger_contexts SET effort='changed'",
        "UPDATE parser_checkpoints SET next_record_index=99",
        "UPDATE ledger_generations SET status='superseded'",
        "UPDATE schema_meta SET value='{}' WHERE key LIKE 'native-language-v1:%'",
        "UPDATE ledger_sources SET path='/outside/rollout.jsonl'",
        "DELETE FROM ledger_usage_events",
        "stream",
    ] {
        let mut timing = start(&f, &path);
        let mut feed = bytes.clone();
        if mutation == "stream" {
            let at = feed
                .windows(7)
                .position(|s| s == b"PRIVATE" || s == b"SYNTHET")
                .unwrap();
            feed[at] = b'X';
        }
        timing.observe(&feed).unwrap();
        let tx = f.db.transaction().unwrap();
        if mutation != "stream" {
            tx.execute_batch(mutation).unwrap();
        }
        assert!(timing.publish(&tx, &key(), id).is_err(), "{mutation}");
        assert_eq!(
            tx.query_row("SELECT count(*) FROM ledger_speed_facts", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
        tx.rollback().unwrap();
    }
}

#[test]
fn growth_requires_a_complete_extent_and_valid_tail() {
    let mut f = Fixture::new();
    let path = paginated(&mut f, false);
    bind(&f, false);
    let bytes = fs::read(&path).unwrap();
    let mut timing = start(&f, &path);
    let size = bytes.len() as u64;
    assert!(timing.extend_size(size + 1, &[]).is_err());
    let mut timing = start(&f, &path);
    timing.observe(&bytes).unwrap();
    assert!(timing.extend_size(size + 1, &vec![0; bytes.len()]).is_err());
    let mut timing = start(&f, &path);
    timing.observe(&bytes).unwrap();
    assert!(timing.extend_size(size, &bytes).is_err());
}

#[test]
#[ignore = "large synthetic archive capacity screen"]
fn large_projected_continuation_fits_without_revisiting_its_body() {
    let mut f = Fixture::new();
    let path = paginated(&mut f, false);
    let mut file = BufWriter::new(fs::OpenOptions::new().append(true).open(&path).unwrap());
    for i in 2..=33_841 {
        let rows = numbered(i, 10 * i);
        for row in &rows {
            writeln!(file, "{row}").unwrap();
        }
        let tool = json!({"type":"response_item","timestamp":rows[5]["timestamp"],"ordinal":10*i+6,
            "payload":{"type":"custom_tool_call_output","output":"PRIVATE"}});
        writeln!(file, "{tool}").unwrap();
    }
    drop(file);
    while usage_ingest::capture(&mut f.db, &f.home, false).unwrap()["baseline_pending"] == true {}
    bind(&f, false);
    let mut timing = start(&f, &path);
    let mut input = BufReader::new(fs::File::open(&path).unwrap());
    let mut row = Vec::new();
    while input.read_until(b'\n', &mut row).unwrap() > 0 {
        timing.observe(&row).unwrap();
        row.clear();
    }
    drop(input);
    fs::remove_file(&path).unwrap();
    let started = std::time::Instant::now();
    materialize(&mut f, timing);
    let bytes = f.scalar::<i64>("SELECT sum(length(evidence_json)) FROM speed_cache_facts");
    eprintln!(
        "synthetic publication {:?}; serialized cached facts {} bytes",
        started.elapsed(),
        bytes
    );
    assert_eq!(
        f.scalar::<i64>("SELECT count(*) FROM ledger_speed_facts WHERE reason=''"),
        33_841
    );
    assert_eq!(
        f.scalar::<i64>("SELECT count(*) FROM speed_cache_tools"),
        33_840
    );
}
