mod common;
use common::*;
use std::fs;
use usage_ingest::{CaptureLimits, capture_with_limits};

#[test]
fn skipped_event_insert_aborts_authority_swap_and_preserves_stage() {
    let f = setup();
    f.corpus();
    f.capture();
    weak(&f, "codex-usage:page:%");
    let limits = CaptureLimits {
        file_bytes: 480,
        batch_bytes: 2000,
    };
    let v = capture_with_limits(&mut f.open(), &f.home, false, limits, &[]).unwrap();
    assert_eq!(v["staged_files"], 1);
    let rev = f.revision();
    let mut db = f.open();
    db.execute_batch(
        "create temp trigger ignore_row before insert on ledger_usage_events
        begin select raise(ignore);end",
    )
    .unwrap();
    assert!(usage_ingest::capture(&mut db, &f.home, false).is_err());
    drop(db);
    assert_eq!(f.revision(), rev);
    assert_eq!(f.totals(), [100, 20, 30]);
    assert_eq!(
        f.scalar::<i64>("select count(*) from ledger_meta where key glob 'source-rebuild:*'"),
        0
    );
    assert!(
        f.scalar::<i64>("select count(*) from schema_meta where key glob 'native-replay-v1:*'") > 0
    );
    assert_eq!(f.capture()["rebuilt_files"], 1);
    assert_eq!(f.totals(), [100, 20, 30]);
}

fn weak(f: &Fixture, scope: &str) {
    let db = f.open();
    db.execute(
        "delete from schema_meta where key like 'native-language-v1:'||?",
        [scope],
    )
    .unwrap();
    db.execute(
        "update parser_checkpoints set state_json=json_remove(state_json,'$.history_dependencies')
        where file_key like ?",
        [scope],
    )
    .unwrap();
}

#[test]
fn upgrades_rotate_after_failures_and_do_not_exceed_discovery_ceiling() {
    let f = setup();
    for i in 0..38 {
        let name = format!("file{i:02}");
        append(
            &f.file(&format!("{name}.jsonl")),
            &[meta(&name), token(100, 1)],
        );
    }
    f.capture();
    weak(&f, "%");
    fs::write(f.file("file00.jsonl"), "broken\n").unwrap();
    let first = f.capture();
    assert_eq!(first["rebuilt_files"], 31, "{first}");
    assert_eq!(first["baseline_pending"], true);
    assert_eq!(first["deferred_files"], 6);
    let second = f.capture();
    assert_eq!(second["rebuilt_files"], 6, "{second}");
    assert_eq!(second["baseline_pending"], false);
    assert_eq!(f.totals(), vec![100; 38]);
    assert_eq!(
        f.scalar::<i64>("select count(*) from ledger_generations where status='superseded'"),
        37
    );
    let revision = f.revision();
    assert_eq!(f.capture()["baseline_pending"], false);
    assert_eq!(f.revision(), revision);
}

#[test]
fn alternate_input_and_all_siblings_must_cover_legacy_checkpoint() {
    let f = setup();
    let (_, page) = f.corpus();
    f.capture();
    weak(&f, "codex-usage:page:%");
    let archived = f.home.join("archived_sessions");
    fs::create_dir(&archived).unwrap();
    let other = archived.join(page.file_name().unwrap());
    fs::rename(&page, &other).unwrap();
    append(&other, &[token(175, 6)]);
    fs::create_dir(f.file("other")).unwrap();
    let sibling = f.file("other").join(page.file_name().unwrap());
    fs::write(&sibling, "broken\n").unwrap();
    assert_eq!(f.capture()["file_errors"], 1);
    assert_eq!(f.totals(), [100, 20, 30]);
    fs::remove_file(sibling).unwrap();
    let limits = CaptureLimits {
        file_bytes: 480,
        batch_bytes: 2000,
    };
    let v = capture_with_limits(&mut f.open(), &f.home, false, limits, &[]).unwrap();
    assert_eq!(v["staged_files"], 1, "{v}");
    assert_eq!(
        f.scalar::<String>("select path from files where file_key like 'codex-usage:page:%'"),
        page.to_str().unwrap()
    );
    assert_eq!(f.totals(), [100, 20, 30]);
    let original = fs::read(&other).unwrap();
    fs::write(&other, "broken\n").unwrap();
    assert_eq!(f.capture()["file_errors"], 1);
    assert_eq!(f.totals(), [100, 20, 30]);
    fs::write(&other, original).unwrap();
    assert_eq!(f.capture()["rebuilt_files"], 1);
    assert_eq!(f.totals(), [100, 20, 30, 25]);
    assert_eq!(
        f.scalar::<i64>("select count(*) from ledger_generations where status='superseded'"),
        1
    );
    assert_eq!(f.capture()["source_bytes_read"], 0);
}

#[test]
fn retained_absent_page_cannot_lose_its_opening_when_a_new_continuation_arrives() {
    let f = setup();
    let (base, page) = f.corpus();
    f.capture();
    let child = f.rollout("33333333-3333-4333-8333-333333333333");
    append(
        &child,
        &[
            header(Some(boundary(PAGE, 6, &page))),
            token(190, 7),
            token(215, 8),
        ],
    );
    let body = fs::read(&page).unwrap();
    fs::remove_file(&page).unwrap();
    let v = f.capture();
    assert_eq!(v["baseline_pending"], false);
    assert_eq!(f.totals(), [100, 20, 30, 25]);
    assert_eq!(
        f.scalar::<i64>("select count(*) from ledger_sources where is_stale"),
        1
    );
    fs::write(&page, body).unwrap();
    for _ in 0..4 {
        if f.capture()["baseline_pending"] == false {
            break;
        }
    }
    assert_eq!(f.totals().iter().sum::<i64>(), 215);
    fs::remove_file(base).unwrap();
    fs::remove_file(page).unwrap();
    append(&child, &[token(240, 9)]);
    assert_eq!(f.capture()["files_appended"], 1);
    assert_eq!(f.totals().iter().sum::<i64>(), 240);
}
