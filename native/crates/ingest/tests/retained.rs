mod common;
use common::*;
use std::fs;

// Manufacture two independently captured worksets for one physical page,
// as old writers did before canonical page ownership.
fn duplicate() -> Fixture {
    let f = setup();
    let (_, page) = f.corpus();
    f.capture();
    let mirror = f
        .home
        .join("archived_sessions")
        .join(page.file_name().unwrap());
    fs::remove_file(page).unwrap();
    let db = f.open();
    db.execute("insert into files select 'mirror',?,session_dir,storage_state,size_bytes,mtime_ns,
        parsed_at,last_seen_at,missing_since,is_missing,session_id,error from files where file_key like 'codex-usage:page:%'",
        [mirror.to_str().unwrap()]).unwrap();
    db.execute_batch("
        insert into parser_checkpoints select 'mirror',byte_offset,next_record_index,next_candidate_index,
          source_device,source_inode,head_sha256,boundary_sha256,session_id,state_json from parser_checkpoints
          where file_key like 'codex-usage:page:%';
        create temp table rows as select * from usage_records where file_key like 'codex-usage:page:%';
        update rows set file_key='mirror',file_path=(select path from files where file_key='mirror');
        insert into usage_records select * from rows;
        create temp table source as select * from ledger_sources where source_key like 'codex-usage:page:%';
        update source set source_id=30,source_key='mirror',path=(select path from files where file_key='mirror');
        insert into ledger_sources select * from source;
        create temp table generation as select * from ledger_generations where record_count=2;
        create temp table events as select * from ledger_usage_events where generation_id=(select generation_id from generation);
        update generation set source_id=30,generation_id=30;
        insert into ledger_generations select * from generation;
        update events set event_id=null,generation_id=30;
        insert into ledger_usage_events select * from events;
    ").unwrap();
    drop(db);
    assert_eq!(f.totals().iter().sum::<i64>(), 200);
    f
}

#[test]
fn retained_only_predecessor_does_not_supply_or_block_new_on_page_counters() {
    let f = duplicate();
    f.capture();
    let child = f.rollout("33333333-3333-4333-8333-333333333333");
    let extent =
        f.scalar::<i64>("select byte_offset from parser_checkpoints where file_key='mirror'");
    let base =
        serde_json::json!({"thread_id":PAGE,"end_ordinal_exclusive":6,"end_byte_offset":extent});
    append(&child, &[header(Some(base)), token(210, 7), token(230, 8)]);
    assert_eq!(f.capture()["baseline_pending"], false);
    assert_eq!(f.totals(), [100, 20, 30, 20]);
    append(&child, &[token(260, 9)]);
    assert_eq!(f.capture()["files_appended"], 1);
    assert_eq!(f.totals(), [100, 20, 30, 20, 30]);
    assert_eq!(f.capture()["source_bytes_read"], 0);
}

#[test]
fn missing_replicas_never_charge_twice_or_rebind_the_parser() {
    let f = duplicate();
    f.capture();
    assert_eq!(f.totals(), [100, 20, 30]);
    assert_eq!(
        f.scalar::<i64>("select count(*) from parser_checkpoints"),
        3
    );
    assert_eq!(
        f.scalar::<i64>("select count(*) from ledger_usage_events"),
        5
    );
    let rev = f.revision();
    assert_eq!(f.capture()["baseline_pending"], false);
    assert_eq!(f.revision(), rev);
    f.open()
        .execute(
            "update ledger_usage_events set turn_id='changed' where generation_id in
        (select generation_id from ledger_generations where status='trusted' and record_count=2)",
            [],
        )
        .unwrap();
    f.capture();
    assert_eq!(f.totals(), [100]);
    assert_eq!(
        f.scalar::<i64>("select count(*) from ledger_generations where status='staging'"),
        2
    );
    assert_eq!(
        f.scalar::<i64>("select count(*) from ledger_sources where is_stale"),
        2
    );
}

#[test]
fn independently_changed_equal_totals_and_incomplete_history_are_not_dominance() {
    for change in [
        "update usage_records set cached_input_tokens=1 where file_key='mirror';
         update ledger_usage_events set cached_input_tokens=1 where generation_id=30",
        "delete from usage_records where file_key='mirror' and record_index=0",
        "update parser_checkpoints set state_json=json_set(state_json,'$.history_boundary_digest','bad') where file_key='mirror'",
        "update ledger_generations set status='staging' where generation_id=30",
    ] {
        let f = duplicate();
        f.open().execute_batch(change).unwrap();
        for _ in 0..2 {
            f.capture();
            assert_eq!(f.totals(), [100], "{change}");
            assert_eq!(
                f.scalar::<i64>("select count(*) from ledger_usage_events"),
                5
            );
        }
    }
}

#[test]
fn failed_election_rolls_back_status_and_receipt() {
    let f = duplicate();
    let rev = f.revision();
    let mut db = f.open();
    db.execute_batch(
        "create temp trigger fail before update of status on ledger_generations
        begin select raise(abort,'election interrupted'); end",
    )
    .unwrap();
    assert!(usage_ingest::capture(&mut db, &f.home, false).is_err());
    drop(db);
    assert_eq!(f.revision(), rev);
    assert_eq!(
        f.scalar::<i64>("select count(*) from schema_meta where key glob 'retained-accounting:*'"),
        0
    );
    assert_eq!(f.totals().iter().sum::<i64>(), 200);
    f.capture();
    assert_eq!(f.totals().iter().sum::<i64>(), 150);
}
