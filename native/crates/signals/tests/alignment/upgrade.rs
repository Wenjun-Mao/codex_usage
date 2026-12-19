use super::*;

pub(super) fn old_cursor(f: &mut Fixture, path: &Path, gap: bool) -> Value {
    let cp = interrupted(f, path);
    assert_eq!(cp["next_record_index"], if gap { 1 } else { 2 });
    cp
}

fn interrupted(f: &mut Fixture, path: &Path) -> Value {
    let end = path.metadata().unwrap().len() + 6000;
    write(path, &result());
    add_response(path, 2);
    capture_to(f, end);
    f.recover();
    let mut cp = cursor(f);
    let mut saved = state(&cp);
    // v3.1.0 called Timing::observe on this tool before it was complete.
    saved["row_drain"] = json!({});
    saved["speed_state"]["last_at"] = json!(AT as f64 + 31000.);
    saved["speed_state"]["reason"] = json!("incomplete_output_projection");
    cp["state_json"] = json!(saved.to_string());
    cp
}

fn install(f: &Fixture, cp: &Value) {
    f.db.execute(
        "UPDATE ledger_meta SET value=? WHERE key LIKE 'native-signals-v1:%'",
        [cp.to_string()],
    )
    .unwrap();
}

pub(super) fn facts(f: &Fixture) -> Vec<String> {
    f.db.prepare(
        "SELECT evidence_json||'|'||signature FROM ledger_speed_facts ORDER BY record_index",
    )
    .unwrap()
    .query_map([], |r| r.get(0))
    .unwrap()
    .collect::<rusqlite::Result<_>>()
    .unwrap()
}

pub(super) fn shifted(f: &Fixture, cp: &Value) {
    install(f, cp);
    f.db.execute_batch("
        DELETE FROM ledger_speed_facts WHERE record_index=1;
        UPDATE ledger_speed_facts SET record_index=record_index-1, reason='trusted_event_mismatch',
            evidence_json=json_set(evidence_json,'$.record_index',record_index-1,'$.reason','trusted_event_mismatch')
            WHERE record_index>1;
        DELETE FROM speed_cache_facts WHERE record_index=1;
        UPDATE speed_cache_facts SET record_index=record_index-1,dirty=1,
            evidence_json=json_set(evidence_json,'$.record_index',record_index-1)
            WHERE record_index>1;
        INSERT INTO speed_cache_dirty SELECT source_key FROM ledger_sources;
        UPDATE ledger_speed_identities SET record_index=record_index-1 WHERE record_index>1;
        INSERT INTO ledger_speed_identities SELECT 'orphan',generation_id,99,1 FROM ledger_generations;
        UPDATE speed_recovery SET status='unmeasurable', reason='unverifiable_or_oversize_source',checkpoint_json='';
        INSERT INTO speed_report_cache VALUES ('stale','{}');
        INSERT INTO speed_html_cache VALUES ('stale','html');
    ").unwrap();
}

#[test]
fn upgrade_replays_dirty_shifted_or_missing_suffix_with_exact_identity_and_tools() {
    for missing in [false, true] {
        let mut f = Fixture::new();
        let path = prefix(&f, true);
        let cp = old_cursor(&mut f, &path, true);
        add_response(&path, 3);
        add_response(&path, 4);
        f.capture();
        let expected = facts(&f);
        assert_eq!(expected.len(), 4);
        let rev = f.revision();
        f.db.execute_batch("CREATE TEMP TABLE intact AS SELECT * FROM speed_cache_facts")
            .unwrap();
        shifted(&f, &cp);
        if missing {
            f.db.execute_batch(
                "DELETE FROM ledger_speed_facts WHERE record_index>=1;
                DELETE FROM speed_cache_facts WHERE record_index>=1;
                INSERT INTO speed_cache_facts SELECT * FROM intact WHERE record_index>=1;
                INSERT INTO speed_cache_facts SELECT source_key,999,'stale',0,0,1 FROM ledger_sources;",
            )
            .unwrap();
        }
        f.reopen();
        let before = f.speed();
        let stats = f.recover();
        assert_eq!(stats["changed"], true, "{stats}");
        assert_eq!(f.speed()["complete"], 1, "{}", f.speed());
        assert_ne!(f.speed()["revision"], before["revision"]);
        assert_eq!(f.revision(), rev);
        assert_eq!(facts(&f), expected);
        assert_eq!(
            f.scalar::<i64>("SELECT count(*) FROM ledger_speed_identities"),
            4
        );
        assert_eq!(f.scalar::<i64>("SELECT count(*) FROM ledger_speed_identities i JOIN ledger_speed_facts f USING(generation_id,record_index,response_id) WHERE conflict=0"),4);
        assert_eq!(f.scalar::<i64>("SELECT count(*) FROM speed_cache_tools"), 1);
        assert_eq!(f.scalar::<i64>("SELECT count(*) FROM speed_cache_facts"), 4);
        assert_eq!(
            f.scalar::<i64>("SELECT count(*) FROM speed_cache_facts WHERE dirty"),
            0
        );
        assert_eq!(f.scalar::<i64>("SELECT count(*) FROM speed_cache_dirty"), 0);
        assert_eq!(f.scalar::<i64>("SELECT count(*) FROM speed_html_cache"), 0);
        assert_eq!(
            f.scalar::<i64>("SELECT count(*) FROM speed_report_cache"),
            0
        );
        assert_eq!(cursor(&f)["next_record_index"], 4);
        let after = f.speed();
        f.reopen();
        assert_eq!(f.recover()["source_opens"], 0);
        assert_eq!(after, f.speed());
        add_response(&path, 5);
        f.capture();
        assert_eq!(cursor(&f)["next_record_index"], 5);
        assert_eq!(
            f.scalar::<i64>("SELECT count(*) FROM ledger_speed_facts WHERE reason=''"),
            4
        );
        f.ensure_private();
    }
}

#[test]
fn recovered_winner_rechecks_a_conflicting_response_from_another_generation() {
    let mut f = Fixture::new();
    let path = prefix(&f, true);
    let cp = old_cursor(&mut f, &path, true);
    add_response(&path, 3);
    f.capture();
    shifted(&f, &cp);
    let other = f.source("independent");
    let mut rows = response(0);
    rows[4]["payload"]["response_id"] = json!("response-2");
    append(&other, &rows);
    f.language();
    let rev = f.revision();
    f.recover();
    assert_eq!(f.revision(), rev);
    assert_eq!(
        f.scalar::<i64>("SELECT count(*) FROM ledger_speed_facts WHERE response_id='response-2'"),
        2
    );
    assert_eq!(
        f.scalar::<i64>(
            "SELECT conflict FROM ledger_speed_identities WHERE response_id='response-2'"
        ),
        1
    );
    assert_eq!(
        f.scalar::<i64>(
            "SELECT record_index FROM ledger_speed_identities WHERE response_id='response-2'"
        ),
        1
    );
    assert_eq!(f.recover()["source_opens"], 0);
}

#[test]
fn corrupt_prefix_keeps_existing_facts_and_a_corrected_proof_retries_once() {
    let mut f = Fixture::new();
    let path = prefix(&f, true);
    let cp = old_cursor(&mut f, &path, true);
    add_response(&path, 3);
    f.capture();
    shifted(&f, &cp);
    let original = facts(&f);
    let before = f.speed();
    let rev = f.revision();
    for field in [
        "boundary_sha256",
        "next_record_index",
        "forged_zero",
        "previous_usage",
        "history_gap_ordinal",
        "speed_state",
    ] {
        let mut bad = cp.clone();
        let mut saved = state(&cp);
        match field {
            "boundary_sha256" => bad[field] = json!("wrong"),
            "next_record_index" => bad[field] = json!(2),
            "forged_zero" => bad["next_record_index"] = json!(0),
            "previous_usage" => saved[field]["cached_input_tokens"] = json!(9),
            "history_gap_ordinal" => saved[field] = json!(7),
            _ => saved[field]["last_at"] = json!(123),
        }
        bad["state_json"] = json!(saved.to_string());
        install(&f, &bad);
        f.recover();
        assert_eq!(facts(&f), original, "{field}");
        assert_eq!(cursor(&f), bad);
        assert_eq!(f.speed(), before);
        assert_eq!(f.recover()["source_opens"], 0);
    }
    install(&f, &cp);
    f.db.execute_batch(
        "CREATE TEMP TRIGGER fail BEFORE INSERT ON ledger_speed_facts
        BEGIN SELECT RAISE(ABORT,'synthetic retry'); END",
    )
    .unwrap();
    assert!(usage_signals::recover(&mut f.db, &f.home).is_err());
    assert_eq!(facts(&f), original);
    assert_eq!(cursor(&f), cp);
    assert_eq!(f.speed(), before);
    f.db.execute_batch("DROP TRIGGER fail").unwrap();
    f.reopen();
    f.recover();
    assert_eq!(f.speed()["complete"], 1);
    assert_eq!(f.revision(), rev);
    assert_eq!(f.recover()["source_opens"], 0);
}

#[test]
fn upgrade_repairs_before_the_first_trusted_event_and_at_an_ordinary_append() {
    for gap in [true, false] {
        let mut f = Fixture::new();
        let path = session(&f, gap);
        if !gap {
            add_response(&path, 0);
        }
        add_response(&path, 1);
        let cp = interrupted(&mut f, &path);
        let n = if gap { 0 } else { 2 };
        assert_eq!(cp["next_record_index"], n);
        install(&f, &cp);
        f.reopen();
        f.capture();
        assert_eq!(f.speed()["complete"], 1, "{}", f.speed());
        assert_eq!(cursor(&f)["next_record_index"], n + 1);
        assert_eq!(
            f.scalar::<String>(
                "SELECT reason FROM ledger_speed_facts WHERE response_id='response-2'"
            ),
            ""
        );
        assert_eq!(f.recover()["source_opens"], 0);
    }
}

#[test]
fn terminated_incomplete_projection_is_not_a_split() {
    let mut f = Fixture::new();
    let path = prefix(&f, true);
    write(
        &path,
        b"{\"type\":\"response_item\",\"payload\":{\"type\":\"message\"}\n",
    );
    f.capture();
    assert_eq!(
        state(&cursor(&f))["speed_state"]["reason"],
        "incomplete_output_projection"
    );
    let prior = facts(&f);
    f.db.execute_batch(
        "CREATE TEMP TRIGGER keep_facts BEFORE DELETE ON ledger_speed_facts
        BEGIN SELECT RAISE(ABORT,'unexpected retraction'); END",
    )
    .unwrap();
    add_response(&path, 2);
    f.capture();
    assert_eq!(f.speed()["complete"], 1);
    assert_eq!(facts(&f)[0], prior[0]);
    assert_eq!(cursor(&f)["next_record_index"], 2);
}
