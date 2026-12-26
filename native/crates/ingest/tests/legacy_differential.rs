//! Optional, hermetic Python reference fixtures. No production Python dependency.
mod common;
use common::*;
#[path = "../../../qualification/reference_process.rs"]
mod reference_process;
use std::path::Path;
use usage_ingest::{CaptureLimits, capture_with_limits};

fn reference(f: &Fixture, body: &str) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .unwrap();
    let script = format!(
        r#"
import sys, json
from pathlib import Path
sys.path[:0]=[sys.argv[1],sys.argv[2]]
from pytest import MonkeyPatch
from codex_usage.ledger_schema import open_ledger
from codex_usage.ledger_queries import load_ledger_records
from codex_usage.ledger_sync import synchronize_parser_workset
from codex_usage.session_cache import load_cached_session_data
from test_retained_replica_accounting import legacy_overlap
from test_paginated_upgrade_rebuild import old_logical_capture, finish
home, path=map(Path,sys.argv[3:])
patch=MonkeyPatch()
{body}
"#
    );
    let result = reference_process::isolated(&f.home, &f.home, None)
        .env("CODEX_HOME", &f.home)
        .current_dir(&f.home)
        .args(["-I", "-B", "-c", &script])
        .arg(root.join("src"))
        .arg(root.join("tests"))
        .arg(&f.home)
        .arg(&f.path)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
#[ignore = "requires repository Python reference environment"]
fn python_legacy_overlap_matches_selection_then_raw_recovery() {
    for mode in [
        "winner",
        "conflict",
        "cache_only",
        "fallback",
        "active_return",
    ] {
        let f = setup();
        reference(
            &f,
            &format!(
                r#"
mode='{mode}'
directories, ledger, page, mirror = legacy_overlap(home, patch, normalize=mode!='cache_only')
mirror.rename(home/'held')
if mode=='fallback':
    load_cached_session_data(directories,cache_database_path=ledger,auto_transitions=False,max_workers=1)
    synchronize_parser_workset(ledger)
if mode in ('conflict','fallback'):
    with open_ledger(ledger) as db:
        db.execute("update usage_records set turn_id='other' where file_key=(select file_key from files where path=?)",(str(page),))
        db.commit()
path.parent.mkdir(exist_ok=True)
with open_ledger(ledger) as a, open_ledger(path) as b:
    a.backup(b)
load_cached_session_data(directories,cache_database_path=ledger,auto_transitions=False,max_workers=1)
synchronize_parser_workset(ledger)
assert sum(r.usage.total_tokens for r in load_ledger_records(ledger))==(100 if mode=='conflict' else 200)
"#
            ),
        );
        f.capture();
        assert_eq!(
            f.totals().iter().sum::<i64>(),
            if mode == "conflict" { 100 } else { 200 },
            "{mode}"
        );
        let revision = f.revision();
        f.capture();
        assert_eq!(revision, f.revision(), "{mode}");
        if mode == "active_return" {
            assert_eq!(f.scalar::<i64>("select count(*) from ledger_sources where is_stale=1 and stale_reason like '%shorter_than_retained_prefix'"),1);
            let page = f.rollout(PAGE);
            std::fs::copy(f.home.join("held"), &page).unwrap();
            let remaining = f.capture();
            assert_eq!(remaining["file_errors"], 0, "{remaining}");
            assert_eq!(f.totals().iter().sum::<i64>(), 200);
            assert_eq!(
                f.scalar::<i64>("select count(*) from ledger_generations"),
                4
            );
            assert_eq!(
                f.scalar::<i64>("select count(*) from ledger_sources where is_stale"),
                0
            );
            assert_eq!(
                f.scalar::<String>(
                    "select path from files where file_key like 'codex-usage:page:%'"
                ),
                page.to_str().unwrap()
            );
            assert_eq!(f.capture()["source_bytes_read"], 0);
        }
        if mode == "winner" {
            let mirror = f.home.join("held").metadata().unwrap();
            reference(
                &f,
                r#"
assert sum(r.usage.total_tokens for r in load_ledger_records(path))==200
mirror=home/'archived_sessions'/next((home/'sessions').glob('*_*jsonl')).name
(home/'held').rename(mirror)
"#,
            );
            let v = f.capture();
            assert_eq!(v["file_errors"], 0, "{v}");
            assert_eq!(f.totals().iter().sum::<i64>(), 200);
            assert_eq!(
                f.scalar::<i64>("select count(*) from parser_checkpoints"),
                2
            );
            // Recheck the selected replica's guards and read its Sound window.
            assert_sound_only(&f, &f.capture(), &mirror, true);
        }
    }
}

// The legacy writer knows nothing about Sound. Its handoff must not
// reparse language or reread an already checked boundary on the next pass.
fn assert_sound_only(f: &Fixture, v: &serde_json::Value, source: &std::fs::Metadata, window: bool) {
    let launch = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_797_984_000);
    let guard = if source.modified().unwrap() >= launch {
        source.len()
    } else {
        0
    };
    assert!(source.len() <= 64 * 1024);
    let block = if window { guard } else { 0 };
    assert_eq!(v["file_errors"], 0);
    assert_eq!(v["files_parsed"], 0);
    assert_eq!(v["history_bytes"], guard);
    assert_eq!(v["parse_bytes"], block);
    assert_eq!(v["source_bytes_read"], guard + block);
    assert_eq!(
        f.scalar::<i64>("SELECT count(*) FROM ledger_audio_events"),
        0
    );
    let rev = f.revision();
    let again = f.capture();
    assert_eq!(again["source_bytes_read"], 0);
    assert_eq!(again["file_errors"], 0);
    assert_eq!(f.revision(), rev);
}

#[test]
#[ignore = "requires repository Python reference environment"]
fn frozen_repair_supersedes_same_offset_old_and_generation_bound_hints() {
    for legacy in [false, true] {
        let mut f = setup();
        f.path = f.home.join(".codex-usage/usage-ledger.sqlite3");
        let (base, page) = f.corpus();
        let body = std::fs::read(&base).unwrap();
        std::fs::remove_file(&base).unwrap();
        f.capture();
        if legacy {
            f.open()
                .execute(
                    "update schema_meta set value=json_remove(value,'$.generation')
                where key glob 'native-language-v1:*'",
                    [],
                )
                .unwrap();
        }
        std::fs::write(&base, body).unwrap();
        reference(
            &f,
            r#"
from codex_usage.session_cache import refresh_cached_session_data
from codex_usage.agent_rebuild import stale_source_keys
from codex_usage.agent_paths import ledger_database_path
assert path.resolve()==ledger_database_path(home)
refresh_cached_session_data([home/'sessions'],cache_database_path=path,
    auto_transitions=False,max_workers=1,refresh_storage_metadata=False,
    max_parse_bytes=16*1024**2,max_total_parse_bytes=64*1024**2,defer_full_fallback=True)
synchronize_parser_workset(path)
key,=stale_source_keys(path)
finish(home,max_bytes=1024**2,source_key=key)
"#,
        );
        let v = f.capture();
        assert_eq!(v["file_errors"], 0, "{v}");
        // The two guards cover the original file: no separate block read.
        assert_sound_only(&f, &v, &base.metadata().unwrap(), false);
        assert_eq!(f.totals(), [100, 20, 30]);
        append(&page, &[token(170, 6)]);
        assert_eq!(f.capture()["files_appended"], 1);
        assert_eq!(f.totals(), [100, 20, 30, 20]);
    }
}

#[test]
#[ignore = "requires repository Python reference environment"]
fn released_replica_signatures_are_reusable_in_both_directions() {
    let f = setup();
    let (_, page) = f.corpus();
    let dir = f.home.join("archived_sessions");
    std::fs::create_dir(&dir).unwrap();
    let mirror = dir.join(page.file_name().unwrap());
    std::fs::copy(&page, &mirror).unwrap();
    f.capture();
    reference(
        &f,
        r#"
from codex_usage.session_cache import refresh_cached_session_data
def refresh():
    result=refresh_cached_session_data([home/'sessions',home/'archived_sessions'],
        cache_database_path=path,auto_transitions=False,max_workers=1,
        refresh_storage_metadata=False,max_parse_bytes=16*1024**2,
        max_total_parse_bytes=64*1024**2,defer_full_fallback=True)
    synchronize_parser_workset(path)
    return result.stats
assert refresh().source_bytes_read==0
mirror=next((home/'archived_sessions').glob('*.jsonl'))
mirror.rename(home/'held')
mirror.write_bytes((home/'held').read_bytes())
assert refresh().source_bytes_read>0
"#,
    );
    let repeat = f.capture();
    assert_eq!(repeat["source_bytes_read"], 0, "{repeat}");
    assert_eq!(repeat["files_parsed"], 0);
    assert_eq!(f.totals(), [100, 20, 30]);
}

#[test]
#[ignore = "requires repository Python reference environment"]
fn python_legacy_logical_slot_and_physical_rebuild_match() {
    let mut f = setup();
    reference(
        &f,
        r#"
source,ledger,page=old_logical_capture(home,patch)
path.parent.mkdir(exist_ok=True)
with open_ledger(ledger) as a, open_ledger(path) as b:
    a.backup(b)
finish(source)
assert sum(r.usage.total_tokens for r in load_ledger_records(ledger))==150
"#,
    );
    f.home = f.home.join("codex");
    let mut count = 0;
    for _ in 0..12 {
        let v = capture_with_limits(
            &mut f.open(),
            &f.home,
            false,
            CaptureLimits {
                file_bytes: 480,
                batch_bytes: 1600,
            },
            &[],
        )
        .unwrap();
        if v["baseline_pending"] == false {
            break;
        }
        assert_eq!(f.totals().iter().sum::<i64>(), 250);
        count += 1;
    }
    assert!(count > 0);
    assert_eq!(f.totals().iter().sum::<i64>(), 150);
    assert_eq!(
        f.scalar::<i64>("select count(*) from ledger_meta where key glob 'source-rebuild:*'"),
        1
    );
    assert_eq!(
        f.scalar::<i64>("select count(*) from ledger_generations where status='superseded'"),
        1
    );
    assert_eq!(f.capture()["file_errors"], 0);
}
