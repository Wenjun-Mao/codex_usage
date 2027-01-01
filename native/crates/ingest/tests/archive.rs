#[path = "archive/commit.rs"]
mod commit;
mod common;
#[path = "common/archive.rs"]
mod compressed;
#[path = "common/receipts.rs"]
mod receipts;
use anyhow::{Result, bail};
use common::*;
use compressed::archive;
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant},
};
use usage_ingest::ArchiveRecovery;

fn counter(total: i64, last: i64, ord: u64) -> Value {
    let mut row = token(total, ord);
    row["payload"]["info"]["last_token_usage"] =
        token(last, ord)["payload"]["info"]["total_token_usage"].clone();
    row
}

fn setup_gap(repeated: bool) -> (Fixture, PathBuf, PathBuf) {
    let f = setup();
    let base = f.rollout(THREAD);
    let page = f.rollout(PAGE);
    append(&base, &[header(None), token(100, 1)]);
    let opening = header(Some(boundary(THREAD, 2, &base)));
    // The referenced end, not the archive's final counter, is authoritative.
    append(&base, &[token(600, 2)]);
    let zst = archive(&base);
    append(&page, &[opening, turn("a", "gpt-6.3-astra", 3)]);
    if repeated {
        append(&page, &[counter(100, 100, 4)]);
    }
    append(&page, &[counter(120, 20, 5), counter(150, 30, 6)]);
    f.capture();
    (f, zst, page)
}

fn drain(f: &Fixture, queue: &mut ArchiveRecovery) -> Result<Option<usize>> {
    drain_on(f, queue, &mut f.open())
}

fn drain_on(
    f: &Fixture,
    queue: &mut ArchiveRecovery,
    db: &mut rusqlite::Connection,
) -> Result<Option<usize>> {
    let start = Instant::now();
    loop {
        let res = queue.advance(db, &f.home, &f.home)?;
        if !queue.pending() {
            return Ok(res);
        }
        if start.elapsed() > Duration::from_secs(30) {
            bail!("test archive worker did not finish")
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn restored_opening_matches_exact_boundary_survives_append_and_restart() -> Result<()> {
    for repeated in [false, true] {
        let (f, zst, page) = setup_gap(repeated);
        let before = fs::read(&zst)?;
        let expected = if repeated { vec![20, 30] } else { vec![30] };
        assert_eq!(f.totals(), expected);
        assert_eq!(
            drain(&f, &mut ArchiveRecovery::default())?,
            Some(usize::from(!repeated))
        );
        assert_eq!(f.totals(), [20, 30]);
        assert!(f.state().get("history_gap_ordinal").is_none());
        assert_eq!(f.state()["history_opening_usage"]["total_tokens"], 100);
        let rev = f.revision();
        assert_eq!(drain(&f, &mut ArchiveRecovery::default())?, None);
        assert_eq!(f.capture()["source_bytes_read"], 0);
        assert_eq!(f.revision(), rev);
        append(&page, &[counter(190, 40, 7)]);
        assert_eq!(f.capture()["files_appended"], 1);
        assert_eq!(f.totals(), [20, 30, 40]);
        assert_eq!(f.state()["history_opening_usage"]["total_tokens"], 100);
        assert_eq!(before, fs::read(zst)?);
        assert!(!f.rollout(THREAD).exists());
    }
    Ok(())
}

#[test]
fn archived_leaf_restores_tail_without_recreating_plaintext() -> Result<()> {
    let (f, _, page) = setup_gap(false);
    append(&page, &[counter(190, 40, 7)]);
    let zst = archive(&page);
    f.capture();
    assert_eq!(drain(&f, &mut ArchiveRecovery::default())?, Some(2));
    assert_eq!(f.totals(), [20, 30, 40]);
    assert!(!page.exists() && zst.is_file());
    assert_eq!(
        f.scalar::<i64>("select count(*) from ledger_sources where is_missing=1 and is_stale=0"),
        1
    );
    let rev = f.revision();
    f.capture();
    assert_eq!(rev, f.revision());
    assert_eq!(drain(&f, &mut ArchiveRecovery::default())?, None);
    assert_eq!(f.totals(), [20, 30, 40]);
    Ok(())
}

#[test]
fn truncated_appended_conflicting_and_corrupt_archives_do_not_replace_a_single_row() {
    for fault in [
        "short",
        "checksum",
        "extra-frame",
        "ambiguous",
        "bad-counter",
        "wrong-owner",
        "ordinal",
        "unbounded",
    ] {
        let (f, zst, page) = setup_gap(false);
        let mut bytes = fs::read(&zst).unwrap();
        match fault {
            "short" => bytes.truncate(bytes.len() - 3),
            "checksum" => *bytes.last_mut().unwrap() ^= 1,
            "extra-frame" => bytes.extend_from_within(..),
            "ambiguous" => {
                let other = f.home.join("archived_sessions");
                fs::create_dir_all(&other).unwrap();
                fs::copy(&zst, other.join(zst.file_name().unwrap())).unwrap();
            }
            "bad-counter" => append(&page, &[counter(190, 41, 7)]),
            "wrong-owner" => {
                let base = f.rollout(THREAD);
                let mut owner = header(None);
                owner["payload"]["id"] = json!(PAGE);
                append(&base, &[owner, token(100, 1)]);
                archive(&base);
                bytes = fs::read(&zst).unwrap();
            }
            "ordinal" => {
                let base = f.rollout(THREAD);
                append(&base, &[header(None), token(100, 3)]);
                archive(&base);
                bytes = fs::read(&zst).unwrap();
            }
            "unbounded" => bytes[5] = 0xff,
            _ => unreachable!(),
        }
        fs::write(zst, bytes).unwrap();
        let rev = f.revision();
        assert!(
            drain(&f, &mut ArchiveRecovery::default()).is_err(),
            "{fault}"
        );
        assert_eq!(f.totals(), [30], "{fault}");
        assert_eq!(f.revision(), rev);
        assert!(f.state()["history_gap_ordinal"].is_number());
    }
}

#[test]
fn rejects_cross_owner_overlap_as_well_as_lost_suffix_and_stale_inputs() {
    for fault in ["overlap", "rewrite", "rewrite-and-grow", "switch"] {
        let (f, zst, page) = setup_gap(false);
        let mut queue = ArchiveRecovery::default();
        if fault == "overlap" {
            append(
                &f.file("other.jsonl"),
                &[meta("another-thread"), token(20, 1)],
            );
            f.capture();
        }
        let totals = f.totals();
        let rev = f.revision();
        assert_eq!(
            queue.advance(&mut f.open(), &f.home, &f.home).unwrap(),
            None
        );
        assert!(queue.pending());
        if fault == "rewrite" {
            fs::write(&page, "short").unwrap();
        }
        if fault == "rewrite-and-grow" {
            // Same owner and valid counters, but not a byte-for-byte append.
            let mut rows = fs::read(&page).unwrap();
            rows.insert(0, b' ');
            fs::write(&page, rows).unwrap();
            append(&page, &[counter(190, 40, 7)]);
        }
        if fault == "switch" {
            let copy = zst.with_extension("copy");
            fs::copy(&zst, &copy).unwrap();
            fs::remove_file(&zst).unwrap();
            fs::rename(&copy, zst).unwrap();
        }
        assert!(drain(&f, &mut queue).is_err(), "{fault}");
        assert_eq!(rev, f.revision());
        assert_eq!(f.totals(), totals);
    }
}

#[test]
fn restored_compressed_page_can_reappear_and_resume_without_recounting() -> Result<()> {
    let (f, _, page) = setup_gap(false);
    let body = fs::read(&page)?;
    let compressed = archive(&page);
    f.capture();
    assert_eq!(drain(&f, &mut ArchiveRecovery::default())?, Some(1));
    fs::remove_file(compressed)?;
    fs::write(&page, body)?;
    append(&page, &[counter(190, 40, 7)]);
    f.capture();
    assert_eq!(drain(&f, &mut ArchiveRecovery::default())?, Some(1));
    assert_eq!(f.totals(), [20, 30, 40]);
    assert_eq!(
        f.scalar::<i64>("select count(*) from ledger_sources where is_missing or is_stale"),
        0
    );
    assert_eq!(f.capture()["source_bytes_read"], 0);
    Ok(())
}

#[test]
fn a_failed_legacy_thread_can_recover_but_cannot_change_owners() -> Result<()> {
    let error = "PaginatedHistoryError: paginated_history_source_unavailable";
    for valid in [true, false] {
        let f = setup();
        let base = f.rollout(THREAD);
        append(&base, &[header(None), token(100, 1)]);
        let page = f.file(&format!("rollout-2026-10-13T00-00-00-{PAGE}.jsonl"));
        let mut opening = header(Some(boundary(THREAD, 2, &base)));
        opening["payload"]["id"] = json!(PAGE);
        archive(&base);
        append(
            &page,
            &[
                opening,
                turn("x", "gpt-6.3-astra", 3),
                counter(120, 20, 4),
                counter(150, 30, 5),
            ],
        );
        f.capture();
        assert!(f.totals().is_empty());
        let db = f.open();
        assert_eq!(
            db.execute(
                "update files set session_id=null,error=?1,file_key=?2",
                (error, PAGE)
            )?,
            1
        );
        assert_eq!(
            db.execute(
                "update ledger_sources set source_key=?1,is_stale=1,error=?2,stale_reason=?2",
                (PAGE, error)
            )?,
            1
        );
        drop(db);
        if !valid {
            fs::write(&page, fs::read_to_string(&page)?.replace(PAGE, THREAD))?;
        }
        let result = drain(&f, &mut ArchiveRecovery::default());
        if valid {
            assert_eq!(result?, Some(2));
            assert_eq!(f.totals(), [20, 30]);
            assert_eq!(f.capture()["source_bytes_read"], 0);
            assert_eq!(drain(&f, &mut ArchiveRecovery::default())?, None);
        } else {
            assert!(result.is_err());
            assert!(f.totals().is_empty());
        }
    }
    Ok(())
}

#[test]
fn writer_rolls_back_language_and_timing_together_then_can_retry() -> Result<()> {
    let (f, _, _) = setup_gap(false);
    let revision = f.revision();
    let mut db = f.open();
    db.execute_batch(
        "CREATE TEMP TRIGGER refuse_timing BEFORE INSERT ON speed_recovery
        BEGIN SELECT raise(ABORT, 'synthetic timing failure'); END;",
    )?;
    let err = drain_on(&f, &mut ArchiveRecovery::default(), &mut db).unwrap_err();
    assert!(
        err.to_string().contains("synthetic timing failure"),
        "{err}"
    );
    drop(db);
    assert_eq!(revision, f.revision());
    assert_eq!(f.totals(), [30]);
    assert!(f.state()["history_gap_ordinal"].is_number());
    assert_eq!(drain(&f, &mut ArchiveRecovery::default())?, Some(1));
    assert_eq!(f.scalar::<i64>("select count(*) from ledger_speed_facts join ledger_generations using(generation_id) where status='trusted'"),2);
    assert_eq!(
        f.scalar::<i64>(
            "select count(*) from ledger_speed_facts where reason='trusted_event_mismatch'"
        ),
        0
    );
    assert_eq!(f.totals(), [20, 30]);
    Ok(())
}

#[test]
fn a_live_append_during_background_replay_does_not_double_count() -> Result<()> {
    let (f, _, page) = setup_gap(false);
    let mut queue = ArchiveRecovery::default();
    assert_eq!(queue.advance(&mut f.open(), &f.home, &f.home)?, None);
    append(&page, &[counter(190, 40, 7)]);
    f.capture();
    assert_eq!(f.totals(), [30, 40]);
    assert_eq!(drain(&f, &mut queue)?, Some(1));
    assert_eq!(f.totals(), [20, 30, 40]);
    assert_eq!(f.capture()["source_bytes_read"], 0);
    Ok(())
}

#[test]
fn repeated_long_context_cannot_expand_into_unbounded_archive_records() -> Result<()> {
    let (f, _, page) = setup_gap(false);
    let rev = f.revision();
    append(&page, &[turn("long", &"x".repeat(1 << 18), 7)]);
    let many = (1..=500)
        .map(|i| counter(150 + i, 1, i as u64 + 7))
        .collect::<Vec<_>>();
    append(&page, &many);
    let err = drain(&f, &mut ArchiveRecovery::default()).unwrap_err();
    assert!(err.to_string().contains("projection limit"), "{err}");
    assert_eq!(rev, f.revision());
    assert_eq!(f.totals(), [30]);
    Ok(())
}

const CHILD: &str = "33333333-3333-4333-8333-333333333333";

#[test]
fn empty_archived_intermediate_must_inherit_the_exact_boundary() -> Result<()> {
    for end in [2, 3] {
        let f = setup();
        let root = f.rollout(THREAD);
        let mid = f.rollout(PAGE);
        append(&root, &[header(None), token(100, 1)]);
        append(&mid, &[header(Some(boundary(THREAD, 2, &root)))]);
        let reference = json!({"thread_id":PAGE,"end_byte_offset":0,"end_ordinal_exclusive":end});
        archive(&root);
        archive(&mid);
        append(
            &f.rollout(CHILD),
            &[
                header(Some(reference)),
                turn("y", "gpt-6.3-astra", 4),
                counter(120, 20, 5),
            ],
        );
        f.capture();
        let result = drain(&f, &mut ArchiveRecovery::default());
        if end == 2 {
            assert_eq!(result?, Some(1));
            assert_eq!(f.totals(), [20]);
        } else {
            assert!(result.is_err());
            assert!(f.totals().is_empty());
        }
    }
    Ok(())
}

#[test]
fn compressed_parent_and_live_child_recover_in_either_order_across_restarts() -> Result<()> {
    for child_first in [false, true] {
        let f = setup();
        let root = f.rollout(THREAD);
        let mid = f.rollout(PAGE);
        let child = f.rollout(CHILD);
        append(&root, &[header(None), token(100, 1)]);
        append(
            &mid,
            &[
                header(Some(boundary(THREAD, 2, &root))),
                turn("x", "gpt-6.3-astra", 3),
                counter(120, 20, 4),
                counter(150, 30, 5),
            ],
        );
        let reference = boundary(PAGE, 6, &mid);
        archive(&root);
        if !child_first {
            f.capture();
        }
        let body = fs::read(&mid)?;
        let z = archive(&mid);
        append(
            &child,
            &[
                header(Some(reference)),
                turn("y", "gpt-6.3-astra", 7),
                counter(200, 50, 8),
                counter(270, 70, 9),
            ],
        );
        f.capture();
        if child_first {
            fs::remove_file(z)?;
            fs::write(&mid, body)?;
            let parked = child.with_extension("parked");
            fs::rename(&child, &parked)?;
            f.capture();
            archive(&mid);
            fs::rename(parked, &child)?;
            f.capture();
        }
        let mut initial = f.totals();
        initial.sort();
        assert_eq!(initial, [30, 70]);
        for expected in if child_first {
            vec![1, 1, 0]
        } else {
            vec![1, 1]
        } {
            assert_eq!(drain(&f, &mut ArchiveRecovery::default())?, Some(expected));
            f.capture();
        }
        assert_eq!(
            f.scalar::<i64>(
                "select count(*) from schema_meta where key glob 'history-invalidation-pending:*'"
            ),
            0
        );
        assert_eq!(
            f.scalar::<i64>("select count(*) from ledger_sources where is_stale"),
            0
        );
        append(&child, &[counter(350, 80, 10)]);
        assert_eq!(f.capture()["files_appended"], 1);
        assert_eq!(drain(&f, &mut ArchiveRecovery::default())?, None);
        assert_eq!(f.capture()["source_bytes_read"], 0);
        let mut totals = f.totals();
        totals.sort();
        assert_eq!(totals, [20, 30, 50, 70, 80]);
    }
    Ok(())
}
