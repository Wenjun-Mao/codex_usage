mod common;
use common::*;
use serde_json::Value;
use std::fs;

fn receipt(f: &Fixture) -> String {
    f.scalar("select value from schema_meta where key glob 'native-language-v1:codex-usage:page:*'")
}

#[test]
fn same_offset_replacement_only_retires_a_proven_predecessor_hint() {
    for damage in [
        "none",
        "wrong_history",
        "wrong_generation",
        "current_digest",
        "wrong_projection",
    ] {
        let f = setup();
        let (base, page) = f.corpus();
        let body = fs::read(&base).unwrap();
        fs::remove_file(&base).unwrap();
        f.capture();
        let prior = receipt(&f);
        fs::write(&base, body).unwrap();
        f.capture();
        assert_eq!(f.totals(), [100, 20, 30]);
        let db = f.open();
        if damage != "current_digest" {
            db.execute("update schema_meta set value=? where key glob 'native-language-v1:codex-usage:page:*'",[prior]).unwrap();
        }
        match damage {
            "wrong_history"=>db.execute("update ledger_meta set value=json_set(value,'$.history_boundary_digest','changed')
                where key glob 'source-rebuild:*'",[]).unwrap(),
            "wrong_generation"=>db.execute("update schema_meta set value=json_set(value,'$.generation',99999)
                where key glob 'native-language-v1:codex-usage:page:*'",[]).unwrap(),
            "current_digest"=>db.execute("update parser_checkpoints set state_json=json_set(state_json,'$.current_turn_id','other')
                where file_key like 'codex-usage:page:%'",[]).unwrap(),
            "wrong_projection"=>db.execute("update usage_records set turn_id='other' where file_key like 'codex-usage:page:%'",[]).unwrap(),
            _=>1,
        };
        drop(db);
        let result = f.capture();
        if damage == "none" {
            assert_eq!(result["file_errors"], 0, "{result}");
            assert_eq!(result["source_bytes_read"], 0);
            assert_eq!(result["files_parsed"], 0);
            append(&page, &[token(175, 6)]);
            assert_eq!(f.capture()["files_appended"], 1);
            assert_eq!(f.totals(), [100, 20, 30, 25]);
        } else {
            assert_eq!(result["file_errors"], 1, "{damage}: {result}");
            assert_eq!(f.totals(), [100, 20, 30]);
        }
    }
}

#[test]
fn prefix_and_conflict_are_published_together_without_a_retry_loop() {
    for broken in [false, true] {
        let f = setup();
        let (base, page) = f.corpus();
        f.capture();
        fs::remove_file(base).unwrap();
        replace(
            &page,
            &[turn("new", "model", 6), token(190, 7), token(240, 8)],
        );
        let offset = page.metadata().unwrap().len();
        if broken {
            use std::io::Write;
            fs::OpenOptions::new()
                .append(true)
                .open(&page)
                .unwrap()
                .write_all(b"{bad json}\n")
                .unwrap();
        } else {
            append(&page, &[token(120, 9)]);
        }
        for _ in 0..2 {
            let stats = f.capture();
            assert_eq!(stats["pending_files"], 1);
            assert_eq!(stats["baseline_pending"], false);
            assert_eq!(stats["file_errors"], 1);
            assert_eq!(f.scalar::<i64>("select count(*) from ledger_sources where is_stale and stale_reason like '%unverified row%'"),1);
            assert_eq!(f.scalar::<i64>("select byte_offset from parser_checkpoints where file_key like 'codex-usage:page:%'"),offset as i64);
            assert_eq!(f.totals(), [100, 20, 30, 40, 50]);
            assert_eq!(f.state()["rebound_ordinal"], 8);
        }
        fs::OpenOptions::new()
            .write(true)
            .open(&page)
            .unwrap()
            .set_len(offset)
            .unwrap();
        append(&page, &[token(260, 9)]);
        assert_eq!(f.capture()["files_appended"], 1);
        assert_eq!(
            f.scalar::<i64>("select count(*) from ledger_sources where is_stale"),
            0
        );
        assert_eq!(f.totals(), [100, 20, 30, 40, 50, 20]);
        assert_eq!(f.capture()["source_bytes_read"], 0);
    }
}

#[test]
fn released_replica_change_rechecks_moved_or_longer_page() {
    const CHANGED: &str =
        "stale append checkpoint: PaginatedHistoryError: paginated_history_replica_source_changed";
    for case in ["moved", "longer", "conflict", "wrong_facts", "unknown"] {
        let f = setup();
        let (_, page) = f.corpus();
        f.capture();
        let archive = f.home.join("archived_sessions");
        fs::create_dir(&archive).unwrap();
        let other = archive.join(page.file_name().unwrap());
        if case == "moved" {
            fs::rename(&page, &other).unwrap();
        } else {
            fs::copy(&page, &other).unwrap();
            if case == "conflict" {
                let data = fs::read_to_string(&other).unwrap().replace(":150", ":151");
                fs::write(&other, data).unwrap();
            }
            append(&other, &[token(240, 6)]);
        }
        let reason = if case == "unknown" {
            format!("{CHANGED}: other")
        } else {
            CHANGED.to_owned()
        };
        let db = f.open();
        db.execute(
            "update files set error=? where file_key like 'codex-usage:page:%'",
            [&reason],
        )
        .unwrap();
        db.execute(
            "update ledger_sources set is_stale=1, error=?1, stale_reason=?1
            where source_key like 'codex-usage:page:%'",
            [&reason],
        )
        .unwrap();
        if case == "wrong_facts" {
            db.execute(
                "update usage_records set turn_id='other' where file_key like 'codex-usage:page:%'",
                [],
            )
            .unwrap();
        }
        drop(db);
        let stats = f.capture();
        let stale = || f.scalar::<i64>("select count(*) from ledger_sources where is_stale");
        if matches!(case, "moved" | "longer") {
            assert_eq!(stats["file_errors"], 0, "{case}: {stats}");
            assert_eq!(stale(), 0);
            let mut expected = vec![100, 20, 30];
            if case == "longer" {
                expected.push(90);
            }
            assert_eq!(f.totals(), expected);
            assert_eq!(f.capture()["source_bytes_read"], 0);
            assert_eq!(f.totals(), expected);
        } else {
            assert_eq!(stats["file_errors"], 1, "{case}: {stats}");
            assert_eq!(stale(), 1);
            assert_eq!(f.totals(), [100, 20, 30]);
        }
    }
}

#[test]
fn released_shorter_diagnostic_requires_exact_new_prefix() {
    for change in ["intact", "changed", "unrecognized"] {
        let f = setup();
        let (_, page) = f.corpus();
        f.capture();
        let dir = f.home.join("archived_sessions");
        fs::create_dir(&dir).unwrap();
        let mirror = dir.join(page.file_name().unwrap());
        fs::copy(&page, &mirror).unwrap();
        append(&mirror, &[token(180, 6)]);
        f.capture();
        fs::remove_file(&mirror).unwrap();
        f.capture();
        let mut diagnostic="stale append checkpoint: PaginatedHistoryError: paginated_history_replica_shorter_than_retained_prefix".to_string();
        if change == "unrecognized" {
            diagnostic.push_str(": other")
        }
        f.open()
            .execute(
                "update files set error=? where file_key like 'codex-usage:page:%'",
                [diagnostic],
            )
            .unwrap();
        append(
            &page,
            &[token(if change == "changed" { 181 } else { 180 }, 6)],
        );
        let result = f.capture();
        assert_eq!(
            result["file_errors"],
            usize::from(change != "intact"),
            "{change}"
        );
        assert_eq!(f.totals(), [100, 20, 30, 30]);
        if change == "intact" {
            append(&page, &[token(210, 7)]);
            f.capture();
            assert_eq!(f.totals(), [100, 20, 30, 30, 30]);
        }
    }
}

#[test]
fn released_replica_hint_needs_exact_stat_set_and_cannot_hide_a_changed_member() {
    let f = setup();
    let (_, page) = f.corpus();
    f.capture();
    let prior = receipt(&f);
    let dir = f.home.join("archived_sessions");
    fs::create_dir(&dir).unwrap();
    let mirror = dir.join(page.file_name().unwrap());
    fs::copy(&page, &mirror).unwrap();
    f.capture();
    let expected: Value = serde_json::from_str(&receipt(&f)).unwrap();
    assert_eq!(expected["members"].as_array().unwrap().len(), 2);
    f.open()
        .execute(
            "update schema_meta set value=? where key glob 'native-language-v1:codex-usage:page:*'",
            [prior],
        )
        .unwrap();
    f.open()
        .execute(
            "delete from schema_meta where key glob 'native-header-v1:*'",
            [],
        )
        .unwrap();
    let v = f.capture();
    assert_eq!(v["files_parsed"], 0);
    assert_eq!(v["source_bytes_read"], 0);
    #[cfg(unix)]
    let old_time = mirror.metadata().unwrap().modified().unwrap();
    let body = fs::read_to_string(&mirror).unwrap();
    fs::write(&mirror, body.replace(":150", ":151")).unwrap();
    #[cfg(unix)]
    fs::OpenOptions::new()
        .write(true)
        .open(&mirror)
        .unwrap()
        .set_modified(old_time)
        .unwrap();
    assert_eq!(f.capture()["file_errors"], 1);
    assert_eq!(f.totals(), [100, 20, 30]);
}

const LEGACY_FAILURE: &str = "source unavailable or malformed during capture";
const INVALID: &str = "stale append checkpoint: inconsistent stored generation";

fn repaired_suffix() -> (Fixture, std::path::PathBuf) {
    let f = setup();
    let p = f.file("rollout-suffix.jsonl");
    append(&p, &[meta(THREAD), token(100, 1)]);
    f.capture();
    let end = p.metadata().unwrap().len();
    append(&p, &[token(120, 2)]);
    let good = p.metadata().unwrap().len();
    append(&p, &[token(-1, 3)]);
    for _ in 0..2 {
        let stats = f.capture();
        assert_eq!(stats["file_errors"], 1);
        assert_eq!(stats["baseline_pending"], false);
        assert_eq!(
            f.scalar::<i64>("select byte_offset from parser_checkpoints"),
            end as i64
        );
        assert_eq!(f.totals(), [100]);
    }
    fs::OpenOptions::new()
        .write(true)
        .open(&p)
        .unwrap()
        .set_len(good)
        .unwrap();
    append(&p, &[token(140, 3)]);
    (f, p)
}

#[test]
fn corrected_untrusted_suffix_resumes_once_after_reopens_and_rollback() {
    for legacy in [false, true] {
        let (f, p) = repaired_suffix();
        let mut db = f.open();
        if legacy {
            db.execute("update files set error=?", [LEGACY_FAILURE])
                .unwrap();
        } else {
            assert!(
                f.scalar::<String>("select error from files")
                    .contains("suffix")
            );
        }
        let rev = f.revision();
        db.execute_batch(
            "create temp trigger fail_repair before insert on ledger_usage_events
            begin select raise(abort,'test rollback'); end;",
        )
        .unwrap();
        assert!(usage_ingest::capture(&mut db, &f.home, false).is_err());
        drop(db);
        assert_eq!(f.revision(), rev);
        assert_eq!(f.totals(), [100]);
        let result = f.capture();
        assert_eq!(result["files_appended"], 1, "{result}");
        assert_eq!(result["file_errors"], 0);
        assert_eq!(result["pending_files"], 0);
        assert!(!f.scalar::<bool>("select is_stale from ledger_sources"));
        assert_eq!(f.totals(), [100, 20, 20]);
        append(&p, &[token(160, 4)]);
        assert_eq!(f.capture()["files_appended"], 1);
        assert_eq!(f.totals(), [100, 20, 20, 20]);
        assert_eq!(
            f.scalar::<i64>("select count(*) from ledger_generations"),
            1
        );
        assert_eq!(f.capture()["source_bytes_read"], 0);
    }
}

#[test]
fn suffix_retry_cannot_override_bad_ownership_facts_guards_or_invalid_diagnostic() {
    for damage in [
        "invalid",
        "invalid_then_short",
        "owner",
        "projection",
        "legacy_projection",
        "state",
        "guard",
    ] {
        let (f, p) = repaired_suffix();
        let db = f.open();
        match damage {
            "invalid" => db.execute("update files set error=?", [INVALID]).unwrap(),
            "invalid_then_short" => {
                db.execute("update files set error=?", [INVALID]).unwrap();
                let raw = fs::read(&p).unwrap();
                fs::write(&p, b"{}\n").unwrap();
                assert_eq!(f.capture()["file_errors"], 1);
                assert_eq!(f.scalar::<String>("select error from files"), INVALID);
                fs::write(&p, raw).unwrap();
                1
            }
            "owner" => db.execute("update parser_checkpoints set session_id='wrong'", []).unwrap(),
            "projection" | "legacy_projection" => {
                if damage == "legacy_projection" {
                    db.execute("update files set error=?", [LEGACY_FAILURE]).unwrap();
                }
                db.execute("update usage_records set turn_id='wrong'", []).unwrap()
            }
            "state" => db.execute("update parser_checkpoints set state_json=json_set(state_json,'$.current_model','wrong')", []).unwrap(),
            "guard" => {
                let raw = fs::read_to_string(&p).unwrap();
                fs::write(&p, raw.replace(":100", ":101")).unwrap();
                let result = f.capture();
                assert_eq!(result["files_appended"], 0);
                assert_eq!(result["file_errors"], 1);
                assert_eq!(f.totals(), [100]);
                assert!(f.scalar::<String>("select error from files").contains("guarded append"));
                continue;
            }
            _ => unreachable!(),
        };
        for _ in 0..2 {
            let result = f.capture();
            assert_eq!(result["file_errors"], 1, "{damage}: {result}");
            assert_eq!(f.scalar::<String>("select error from files"), INVALID);
            assert_eq!(f.totals(), [100]);
        }
    }
}
