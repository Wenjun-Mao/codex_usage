mod common;
use common::*;
use std::fs;

const MISSING: &str = "PaginatedHistoryError: paginated_history_source_unavailable";

// v2.14 could promote the source key after a failed header read, leaving
// the old path-keyed files row marked missing, with no ledger_sources row.
fn failed_pair(page_key: Option<&str>, restore: bool) -> (Fixture, String, String) {
    let f = setup();
    let (_, page) = f.corpus();
    let path = if page_key.is_some() {
        fs::remove_file(&page).unwrap();
        let plain = f.rollout(THREAD);
        fs::write(&plain, "").unwrap();
        append(&plain, &[meta(THREAD), token(100, 1)]);
        plain
    } else {
        page
    };
    let raw = fs::read(&path).unwrap();
    fs::write(&path, &raw[..18]).unwrap();
    f.capture();
    let old: String =
        f.scalar("select file_key from files where file_key like 'codex-usage:fallback:%'");
    let owner = page_key
        .map(str::to_owned)
        .unwrap_or_else(|| format!("codex-usage:page:{PAGE}"));
    let db = f.open();
    assert_eq!(
        db.execute(
            "update files set parsed_at=last_seen_at, error=?, is_missing=1,
        missing_since=last_seen_at where file_key=?",
            (MISSING, &old)
        )
        .unwrap(),
        1
    );
    assert_eq!(
        db.execute(
            "update ledger_sources set source_key=?1, is_stale=1,
        error=?2, stale_reason=?2 where source_key=?3",
            (&owner, MISSING, &old)
        )
        .unwrap(),
        1
    );
    db.execute(
        "insert into files select ?1,path,session_dir,storage_state,size_bytes,mtime_ns,
        parsed_at,last_seen_at,'',0,null,error from files where file_key=?2",
        (&owner, &old),
    )
    .unwrap();
    if restore {
        fs::write(path, raw).unwrap();
    } else {
        fs::remove_file(path).unwrap();
    }
    (f, old, owner)
}

#[test]
fn unavailable_placeholder_cannot_block_other_sessions_or_the_next_capture() {
    for key in [None, Some("33333333-3333-4333-8333-333333333333")] {
        let (f, _, _) = failed_pair(key, false);
        let other = f.file("unrelated.jsonl");
        append(&other, &[meta("unrelated"), token(27, 1)]);
        let mut expected = f.totals();
        expected.push(27);
        f.capture();
        assert_eq!(f.totals(), expected);
        append(&other, &[token(31, 2)]);
        expected.push(4);
        f.capture();
        assert_eq!(f.totals(), expected);
        assert_eq!(f.capture()["source_bytes_read"], 0);
        assert_eq!(f.totals(), expected);
    }
}

#[test]
fn recovered_page_requires_fresh_parsing_and_never_doubles_usage() {
    let (f, _, _) = failed_pair(None, true);
    let page = f.rollout(PAGE);
    let raw = fs::read(&page).unwrap();
    fs::remove_file(&page).unwrap();
    f.capture();
    assert_eq!(f.totals(), [100]);
    fs::write(&page, raw).unwrap();
    let stats = f.capture();
    assert_eq!(stats["files_full_parsed"], 1, "{stats}");
    assert_eq!(stats["files_appended"], 0);
    assert_eq!(f.totals(), [100, 20, 30]);
    assert_eq!(
        f.scalar::<i64>("select count(*) from files where file_key like 'codex-usage:fallback:%'"),
        0
    );
    assert_eq!(f.capture()["source_bytes_read"], 0);
    assert_eq!(f.totals(), [100, 20, 30]);
}

#[test]
fn an_unavailable_page_cannot_lend_its_key_to_a_different_thread() {
    let (f, _, _) = failed_pair(None, true);
    let page = f.rollout(PAGE);
    let raw = fs::read_to_string(&page).unwrap();
    fs::write(&page, raw.replace(THREAD, PAGE)).unwrap();
    for _ in 0..2 {
        let stats = f.capture();
        assert_eq!(stats["file_errors"], 1, "{stats}");
        assert_eq!(f.totals(), [100]);
        assert_eq!(
            f.scalar::<i64>("select count(*) from parser_checkpoints"),
            1
        );
    }
}

#[test]
fn unavailable_plain_owner_still_rejects_a_different_header() {
    let (f, _, _) = failed_pair(Some("33333333-3333-4333-8333-333333333333"), true);
    let other = f.file("unrelated.jsonl");
    append(&other, &[meta("unrelated"), token(27, 1)]);
    for _ in 0..2 {
        let stats = f.capture();
        assert_eq!(stats["file_errors"], 1, "{stats}");
        assert_eq!(f.totals(), [27]);
        assert_eq!(
            f.scalar::<i64>("select count(*) from parser_checkpoints"),
            1
        );
    }
}

#[test]
fn missing_thread_can_return_with_its_own_header_and_resume_once() {
    for paginated in [false, true] {
        let (f, _, _) = failed_pair(Some(THREAD), false);
        f.capture();
        let path = f.rollout(THREAD);
        let first = if paginated {
            header(None)
        } else {
            meta(THREAD)
        };
        append(&path, &[first, token(100, 1)]);
        let stats = f.capture();
        assert_eq!(stats["files_full_parsed"], 1, "{stats}");
        assert_eq!(stats["files_appended"], 0);
        assert_eq!(stats["file_errors"], 0);
        assert_eq!(f.totals(), [100]);
        assert_eq!(f.scalar::<i64>("select count(*) from files"), 1);
        append(&path, &[token(119, 2)]);
        assert_eq!(f.capture()["files_appended"], 1);
        assert_eq!(f.totals(), [100, 19]);
        assert_eq!(f.capture()["source_bytes_read"], 0);
        assert_eq!(f.totals(), [100, 19]);
    }
}

#[test]
fn failed_thread_keeps_its_identity_through_bad_header_and_path_retries() {
    let (f, _, _) = failed_pair(Some(THREAD), false);
    let unrelated = f.file("unrelated.jsonl");
    append(&unrelated, &[meta("unrelated"), token(27, 1)]);
    let moved = f.file("elsewhere.jsonl");
    append(&moved, &[meta(THREAD), token(900, 1)]);
    assert_eq!(f.capture()["file_errors"], 1);
    assert_eq!(f.totals(), [27]);
    fs::remove_file(moved).unwrap();
    let path = f.rollout(THREAD);
    append(&path, &[meta(PAGE), token(900, 1)]);
    for _ in 0..2 {
        assert_eq!(f.capture()["file_errors"], 1);
        assert_eq!(f.totals(), [27]);
    }
    fs::remove_file(&path).unwrap();
    append(&path, &[meta(THREAD), token(100, 1)]);
    assert_eq!(f.capture()["files_full_parsed"], 1);
    assert_eq!(f.totals(), [27, 100]);
}

#[test]
fn same_thread_lookup_is_not_an_exception_to_existing_ownership_evidence() {
    for sql in [
        "update files set session_id='unresolved' where file_key=?",
        "insert into schema_meta values('native-language-v1:'||?,'{}')",
        "insert into schema_meta values('history-invalidation-pending:'||?,'1')",
        "insert into schema_meta values('native-upgrade:'||?,'marker')",
        "insert into transition_candidates values(?,0,'2026-11-01',0,'owner','path','test')",
        "update ledger_sources set is_stale=0 where source_key=?",
        "update ledger_sources set stale_reason='different' where source_key=?",
        "update files set error='PaginatedHistoryError: paginated_history_source_changed' where file_key=?",
    ] {
        let (f, _, _) = failed_pair(Some(THREAD), true);
        assert_eq!(f.open().execute(sql, [THREAD]).unwrap(), 1);
        for _ in 0..2 {
            let stats = f.capture();
            assert_eq!(stats["file_errors"], 1, "{sql}: {stats}");
            assert!(f.totals().is_empty());
        }
    }
}

#[test]
fn ambiguous_path_with_competing_evidence_still_aborts_atomically() {
    for defect in [
        "session",
        "facts",
        "receipt",
        "pending",
        "upgrade",
        "changed_not_unavailable",
        "unknown_error",
        "not_missing",
        "wrong_key",
    ] {
        let (f, old, _) = failed_pair(Some("33333333-3333-4333-8333-333333333333"), true);
        let db = f.open();
        let sql = match defect {
            "session" => "update files set session_id='unresolved' where file_key=?",
            "facts" => {
                "insert into transition_candidates values(?,0,'2026-11-01',0,'owner','path','test')"
            }
            "receipt" => "insert into schema_meta values('native-language-v1:'||?,'{}')",
            "pending" => "insert into schema_meta values('history-invalidation-pending:'||?,'1')",
            "upgrade" => "insert into schema_meta values('native-upgrade:'||?,'marker')",
            "changed_not_unavailable" => {
                "update files set error='PaginatedHistoryError: paginated_history_source_changed' where file_key=?"
            }
            "unknown_error" => "update files set error=error||': other' where file_key=?",
            "not_missing" => "update files set is_missing=0 where file_key=?",
            "wrong_key" => "update files set file_key=file_key||'other' where file_key=?",
            _ => unreachable!(),
        };
        assert_eq!(db.execute(sql, [&old]).unwrap(), 1);
        drop(db);
        let revision = f.revision();
        let error = usage_ingest::capture(&mut f.open(), &f.home, false).unwrap_err();
        assert!(
            error.to_string().contains("ambiguous stored source path"),
            "{defect}: {error}"
        );
        assert_eq!(f.revision(), revision);
        assert_eq!(f.scalar::<i64>("select count(*) from files"), 2);
        assert!(f.totals().is_empty());
    }
}
