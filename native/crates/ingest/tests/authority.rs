mod common;
use common::*;
use serde_json::json;
use std::fs;

#[test]
fn split_header_promotes_without_leaving_a_stale_owner() {
    let f = setup();
    let p = f.file("provisional.jsonl");
    let row = meta("durable").to_string();
    fs::write(&p, &row[..28]).unwrap();
    let stats = f.capture();
    assert_eq!(stats["file_errors"], 0);
    assert_eq!(stats["pending_bytes"], 28);
    assert!(f.totals().is_empty());
    let first = f.revision();
    f.capture();
    assert_eq!(f.revision(), first);
    append_after(&p, &row[28..]);
    append(&p, &[token(32, 1)]);
    assert_eq!(f.capture()["files_full_parsed"], 1);
    assert_eq!(f.totals(), [32]);
    assert_eq!(f.scalar::<i64>("select count(*) from files"), 1);
    assert_eq!(
        f.scalar::<String>("select source_key from ledger_sources"),
        "durable"
    );
    assert_eq!(f.scalar::<i64>("select count(*) from ledger_sources"), 1);
}

fn append_after(p: &std::path::Path, line: &str) {
    use std::io::Write;
    writeln!(
        fs::OpenOptions::new().append(true).open(p).unwrap(),
        "{line}"
    )
    .unwrap();
}

#[test]
fn released_unparsed_canonical_page_needs_new_evidence() {
    for defect in ["none", "session", "proof", "changed_header"] {
        let f = setup();
        let (_, page) = f.corpus();
        let archive = f.home.join("archived_sessions");
        fs::create_dir(&archive).unwrap();
        let mirror = archive.join(page.file_name().unwrap());
        let original = fs::read_to_string(&page).unwrap();
        fs::write(&mirror, original.replace(":150", ":151")).unwrap();
        assert_eq!(f.capture()["file_errors"], 1);
        assert_eq!(f.totals(), [100]);
        fs::remove_file(&mirror).unwrap();
        let db = f.open();
        let key = format!("codex-usage:page:{PAGE}");
        let reason = "PaginatedHistoryError: paginated_history_source_changed";
        assert_eq!(
            db.execute(
                "update files set parsed_at=last_seen_at, error=?1 where file_key=?2",
                (reason, &key)
            )
            .unwrap(),
            1
        );
        db.execute(
            "update ledger_sources set is_stale=1,error=?1,stale_reason=?1 where source_key=?2",
            (reason, &key),
        )
        .unwrap();
        match defect {
            "session" => {
                db.execute(
                    "update files set session_id=? where file_key=?",
                    (THREAD, &key),
                )
                .unwrap();
            }
            "proof" => {
                db.execute(
                    "insert into schema_meta values('native-language-v1:'||?,'{}')",
                    [&key],
                )
                .unwrap();
            }
            "changed_header" => fs::write(&page, original.replace(THREAD, PAGE)).unwrap(),
            _ => {}
        }
        drop(db);
        let stats = f.capture();
        if defect == "none" {
            assert_eq!(stats["files_full_parsed"], 1, "{stats}");
            assert_eq!(stats["files_appended"], 0);
            assert_eq!(f.totals(), [100, 20, 30]);
            assert_eq!(f.capture()["source_bytes_read"], 0);
            assert_eq!(f.totals(), [100, 20, 30]);
        } else {
            assert_eq!(f.totals(), [100], "{defect}: {stats}");
            assert_eq!(stats["file_errors"], 1);
        }
    }
}

#[test]
fn failed_foreign_inventory_is_not_a_parser_checkpoint() {
    for defect in [
        "none",
        "session",
        "facts",
        "mismatch",
        "other_error",
        "receipt",
    ] {
        let f = setup();
        let (_, page) = f.corpus();
        let complete = fs::read(&page).unwrap();
        fs::write(&page, &complete[..18]).unwrap();
        f.capture();
        assert_eq!(f.totals(), [100]);
        let key: String =
            f.scalar("select file_key from files where file_key like 'codex-usage:fallback:%'");
        let db = f.open();
        let reason = if defect == "other_error" {
            "PaginatedHistoryError: unknown"
        } else {
            "PaginatedHistoryError: paginated_history_source_changed"
        };
        db.execute(
            "update files set parsed_at=last_seen_at,error=? where file_key=?",
            (reason, &key),
        )
        .unwrap();
        db.execute(
            "update ledger_sources set is_stale=1,stale_reason=?1,error=?1 where source_key=?2",
            (reason, &key),
        )
        .unwrap();
        match defect {
            "session" => {
                db.execute(
                    "update files set session_id=? where file_key=?",
                    (THREAD, &key),
                )
                .unwrap();
            }
            "facts" => {
                db.execute(
                    "insert into transition_candidates values(?,0,?,0,?,'path','test')",
                    (&key, TIME, THREAD),
                )
                .unwrap();
            }
            "mismatch" => {
                db.execute(
                    "update ledger_sources set stale_reason='' where source_key=?",
                    [&key],
                )
                .unwrap();
            }
            "receipt" => {
                db.execute(
                    "insert into schema_meta values('native-language-v1:'||?,'{}')",
                    [&key],
                )
                .unwrap();
            }
            _ => {}
        }
        drop(db);
        fs::write(&page, &complete).unwrap();
        let stats = f.capture();
        if defect == "none" {
            assert_eq!(stats["files_full_parsed"], 1);
            assert_eq!(stats["file_errors"], 0);
            assert_eq!(f.totals(), [100, 20, 30]);
            assert_eq!(f.scalar::<i64>("select count(*) from ledger_sources"), 2);
            assert_eq!(f.capture()["source_bytes_read"], 0);
            assert_eq!(f.totals(), [100, 20, 30]);
        } else {
            assert_eq!(stats["file_errors"], 1, "{defect}");
            assert_eq!(f.totals(), [100], "{defect}");
            assert_eq!(
                f.scalar::<i64>("select count(*) from ledger_sources where is_stale"),
                1
            );
        }
    }
}

#[test]
fn late_newline_after_an_anchor_preserves_the_gap_baseline() {
    let f = setup();
    let (base, page) = f.corpus();
    fs::remove_file(base).unwrap();
    let len = page.metadata().unwrap().len();
    fs::OpenOptions::new()
        .write(true)
        .open(&page)
        .unwrap()
        .set_len(len - 1)
        .unwrap();
    assert_eq!(f.capture()["file_errors"], 0);
    assert_eq!(f.totals(), [30]);
    append_after(&page, "");
    append(&page, &[token(175, 6)]);
    assert_eq!(f.capture()["files_appended"], 1);
    assert_eq!(f.totals(), [30, 25]);
}

#[test]
fn retained_identity_disagreement_blocks_usage() {
    let f = setup();
    let (_, page) = f.corpus();
    f.capture();
    f.open()
        .execute(
            "update schema_meta set value=json_set(value,'$.canonical_key','another')
        where key='paginated-physical:'||?",
            [PAGE],
        )
        .unwrap();
    append(&page, &[token(170, 6)]);
    assert_eq!(f.capture()["file_errors"], 1);
    assert_eq!(f.totals(), [100, 20, 30]);
}

#[test]
fn missing_owner_does_not_let_a_new_generation_claim_an_orphan() {
    let f = setup();
    let path = f.file("root.jsonl");
    append(&path, &[meta("root"), token(100, 1)]);
    f.capture();
    let rev = f.revision();
    f.open().execute("delete from files", []).unwrap();
    append(&path, &[token(170, 2)]);
    let err = usage_ingest::capture(&mut f.open(), &f.home, false).unwrap_err();
    assert!(err.to_string().contains("lacks its parser owner"));
    assert_eq!(f.totals(), [100]);
    assert_eq!(f.revision(), rev);
}

#[test]
fn conflicting_ancestor_blocks_descendant_until_verified() {
    let f = setup();
    let (base, page) = f.corpus();
    f.capture();
    let original = fs::read_to_string(&base).unwrap();
    fs::write(&base, original.replace(":100", ":105")).unwrap();
    append(&page, &[token(175, 6)]);
    assert_eq!(f.capture()["file_errors"], 2);
    assert_eq!(f.totals(), [100, 20, 30]);
    assert_eq!(
        f.scalar::<i64>("select count(*) from ledger_sources where is_stale"),
        2
    );
    fs::write(&base, original).unwrap();
    assert_eq!(f.capture()["file_errors"], 0);
    assert_eq!(f.totals(), [100, 20, 30, 25]);
}

#[test]
fn replayed_suffix_does_not_recharge_after_base_restoration() {
    let f = setup();
    let (base, page) = f.corpus();
    let original = fs::read(&base).unwrap();
    fs::remove_file(&base).unwrap();
    f.capture();
    replace(
        &page,
        &[
            turn("later", "current", 6),
            token(185, 7),
            turn("stale", "old", 3),
            token(120, 4),
            token(150, 5),
            token(205, 8),
        ],
    );
    f.capture();
    assert_eq!(f.totals(), [30, 35, 20]);
    fs::write(base, original).unwrap();
    assert_eq!(f.capture()["file_errors"], 0);
    assert_eq!(f.totals(), [100, 20, 30, 35, 20]);
    assert_eq!(f.state()["current_model"], "current");
    assert_eq!(f.state()["rebound_ordinal"], 8);
}

#[cfg(unix)]
#[test]
fn symbolic_links_are_not_owned_sources() {
    let f = setup();
    let outside = f.root.path().join("outside.jsonl");
    append(&outside, &[meta("not-owned"), token(30, 1)]);
    std::os::unix::fs::symlink(outside, f.file("alias.jsonl")).unwrap();
    assert_eq!(f.capture()["files_total"], 0);
    assert!(f.totals().is_empty());
}

#[test]
fn transitions_require_checkout_evidence_and_strict_predecessors() {
    let f = setup();
    let repo = f.home.join("Project Two");
    fs::create_dir_all(repo.join(".git")).unwrap();
    fs::write(
        repo.join(".git/config"),
        "[remote \"origin\"]\n url = git@example.invalid:org/New.git\n",
    )
    .unwrap();
    let observed = "2026-10-13T01:00:01Z";
    let call = json!({"timestamp":observed,"type":"response_item","payload":{"type":"function_call","arguments":json!({"workdir":repo}).to_string()}});
    let p = f.file("main.jsonl");
    append(&p, &[meta("main"), token(70, 1), call]);
    let child = f.file("child.jsonl");
    append(&child, &[meta("child"), token(90, 1)]);
    let state = rusqlite::Connection::open(f.home.join("state_5.sqlite")).unwrap();
    state
        .execute(
            "create table threads(id text,cwd text,updated_at integer)",
            [],
        )
        .unwrap();
    state
        .execute(
            "insert into threads values('child',?,1791853202)",
            [repo.to_str().unwrap()],
        )
        .unwrap();
    drop(state);
    f.capture();
    assert_eq!(
        f.scalar::<i64>("select count(*) from ledger_transitions"),
        0
    );
    let mut db = f.open();
    let stats = usage_ingest::capture(&mut db, &f.home, true).unwrap();
    assert_eq!(stats["files_reused"], 2);
    drop(db);
    assert_eq!(f.scalar::<i64>("select count(*) from ledger_transitions where target_key='https://example.invalid/org/new'"),2);
    assert_eq!(
        f.scalar::<i64>("select count(*) from dirty_transition_tasks"),
        0
    );
    let rev = f.revision();
    usage_ingest::capture(&mut f.open(), &f.home, true).unwrap();
    assert_eq!(f.revision(), rev);
}
