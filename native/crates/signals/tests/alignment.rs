mod common;
#[path = "alignment/upgrade.rs"]
mod upgrade;
use common::*;
use serde_json::{Value, json};
use std::{
    fs::OpenOptions,
    io::Write,
    path::{Path, PathBuf},
};
use usage_ingest::{CaptureLimits, capture_with_limits};

const TASK: &str = "11111111-1111-4111-8111-111111111111";
const PAGE: &str = "22222222-2222-4222-8222-222222222222";

fn add_response(path: &Path, n: i64) {
    let mut rows = response(n);
    for (i, row) in rows.iter_mut().enumerate() {
        row["ordinal"] = json!(10 + 10 * n + i as i64);
    }
    append(path, &rows);
}

fn session(f: &Fixture, gap: bool) -> PathBuf {
    if gap {
        let path = f.home.join(format!(
            "sessions/rollout-2026-10-08T12-00-00-{TASK}_{PAGE}.jsonl"
        ));
        append(
            &path,
            &[
                json!({"type":"session_meta","timestamp":"2026-10-08T12:00:00Z",
            "ordinal":7,"payload":{"id":TASK,"history_mode":"paginated","cwd":"/synthetic/project",
                "history_base":{"thread_id":TASK,"end_ordinal_exclusive":7,"end_byte_offset":1000}}}),
            ],
        );
        path
    } else {
        f.source(TASK)
    }
}

fn prefix(f: &Fixture, gap: bool) -> PathBuf {
    let path = session(f, gap);
    add_response(&path, 0);
    add_response(&path, 1);
    path
}

fn write(path: &Path, bytes: &[u8]) {
    OpenOptions::new()
        .append(true)
        .open(path)
        .unwrap()
        .write_all(bytes)
        .unwrap();
}

fn result() -> Vec<u8> {
    let row = json!({"type":"response_item","timestamp":"2026-10-08T12:00:31Z","ordinal":26,
        "payload":{"type":"custom_tool_call_output","call_id":"synthetic",
            "output":format!("{}\u{1f33f}PRIVATE","a".repeat(12000))}});
    format!("{row}\n").into_bytes()
}

fn cursor(f: &Fixture) -> Value {
    f.scalar("SELECT value FROM ledger_meta WHERE key LIKE 'native-signals-v1:%'")
}

fn state(cp: &Value) -> Value {
    serde_json::from_str(cp["state_json"].as_str().unwrap()).unwrap()
}

fn capture_to(f: &mut Fixture, limit: u64) {
    let result = capture_with_limits(
        &mut f.db,
        &f.home,
        false,
        CaptureLimits {
            file_bytes: limit,
            batch_bytes: limit,
        },
        &[],
    )
    .unwrap();
    assert_eq!(result["baseline_pending"], true, "{result}");
}

#[test]
fn captured_and_physical_eof_preserve_drains_for_normal_and_blocked_openings() {
    for (gap, physical) in [(true, false), (false, false), (true, true), (false, true)] {
        let mut f = Fixture::new();
        let path = prefix(&f, gap);
        let tool = result();
        let cut = tool.iter().position(|c| !c.is_ascii()).unwrap() + 1;
        let end = path.metadata().unwrap().len() + cut as u64;
        if physical {
            write(&path, &tool[..cut]);
            f.language();
        } else {
            write(&path, &tool);
            add_response(&path, 2);
            capture_to(&mut f, end);
        }
        let before = f.revision();
        f.recover();
        assert_eq!(f.revision(), before);
        let cp = cursor(&f);
        assert_eq!(cp["byte_offset"], end);
        assert_eq!(cp["next_record_index"], if gap { 1 } else { 2 });
        assert_eq!(state(&cp)["row_drain"]["relevance"], "bounded");
        assert_eq!(f.scalar::<i64>("SELECT count(*) FROM speed_cache_tools"), 0);
        f.ensure_private();
        f.reopen();
        if physical {
            write(&path, &tool[cut..]);
            add_response(&path, 2);
        }
        f.capture();
        let expected = if gap { 2 } else { 3 };
        assert_eq!(cursor(&f)["next_record_index"], expected);
        assert_eq!(state(&cursor(&f))["row_drain"], json!({}));
        assert_eq!(
            f.scalar::<i64>("SELECT count(*) FROM ledger_speed_facts"),
            expected
        );
        assert_eq!(
            f.scalar::<String>(
                "SELECT reason FROM ledger_speed_facts WHERE response_id='response-1'"
            ),
            "tool_execution_overlap"
        );
        assert_eq!(
            f.scalar::<String>(
                "SELECT reason FROM ledger_speed_facts WHERE response_id='response-2'"
            ),
            ""
        );
        assert_eq!(f.scalar::<i64>("SELECT count(*) FROM speed_cache_tools"), 1);
        assert_eq!(f.recover()["source_opens"], 0);
        f.ensure_private();
    }
}

#[test]
fn a_complete_unterminated_tool_is_applied_once_before_the_next_newline() {
    let mut f = Fixture::new();
    let path = prefix(&f, true);
    let tool = result();
    write(&path, &tool[..tool.len() - 1]);
    f.capture();
    assert_eq!(f.reason(), "tool_execution_overlap");
    f.reopen();
    write(&path, b"\n");
    add_response(&path, 2);
    f.capture();
    assert_eq!(cursor(&f)["next_record_index"], 2);
    assert_eq!(f.scalar::<i64>("SELECT count(*) FROM speed_cache_tools"), 1);
    assert_eq!(
        f.scalar::<i64>("SELECT count(*) FROM ledger_speed_facts WHERE reason=''"),
        1
    );
}

const SLICE: u64 = 16 << 20;

fn huge_tool(path: &Path, bytes: u64) {
    use std::io::{Read, copy, repeat};
    let mut file = OpenOptions::new().append(true).open(path).unwrap();
    write!(file, "{{\"type\":\"response_item\",\"timestamp\":\"2026-10-08T12:01:34Z\",\"ordinal\":46,\"payload\":{{\"type\":\"custom_tool_call_output\",\"output\":\"PRIVATE\u{1f33f}").unwrap();
    copy(&mut repeat(b'x').take(bytes), &mut file).unwrap();
    writeln!(file, "\"}}}}").unwrap();
}

#[test]
fn byte_zero_replay_can_cross_an_oversize_non_ascii_tool_result() {
    for gap in [false, true] {
        let mut f = Fixture::new();
        let path = prefix(&f, gap);
        add_response(&path, 2);
        add_response(&path, 3);
        huge_tool(&path, SLICE + 1234);
        add_response(&path, 4);
        f.language();
        f.language();
        let rev = f.revision();
        let stats = f.recover();
        assert_eq!(stats["sources"], 2, "{stats}");
        assert_eq!(f.speed()["complete"], 1, "{}", f.speed());
        assert_eq!(
            f.scalar::<i64>("SELECT count(*) FROM ledger_speed_facts WHERE reason=''"),
            if gap { 4 } else { 5 }
        );
        assert_eq!(f.scalar::<i64>("SELECT count(*) FROM speed_cache_tools"), 1);
        assert_eq!(f.revision(), rev);
        f.ensure_private();
    }
}

#[test]
fn interrupted_old_pending_replay_discards_later_cursor_and_survives_growth() {
    use upgrade::{facts, old_cursor, shifted};
    let mut f = Fixture::new();
    let path = prefix(&f, true);
    let cp = old_cursor(&mut f, &path, true);
    add_response(&path, 3);
    huge_tool(&path, 2 * SLICE + 65536);
    add_response(&path, 4);
    for _ in 0..3 {
        f.language();
    }
    f.recover();
    let end = cursor(&f);
    let expected = facts(&f);
    assert_eq!(expected.len(), 4);
    shifted(&f, &cp);
    f.db.execute(
        "UPDATE speed_recovery SET status='pending',reason='',checkpoint_json=?",
        [end.to_string()],
    )
    .unwrap();
    let stats = f.recover();
    assert!(stats["source_bytes"].as_u64().unwrap() <= 3 * (SLICE + 640 * 1024));
    assert_eq!(f.speed()["pending"], 1);
    assert_eq!(facts(&f), expected[..3]);
    assert_eq!(
        f.scalar::<i64>("SELECT count(*) FROM ledger_speed_identities"),
        3
    );
    let pending: Value = f.scalar("SELECT checkpoint_json FROM speed_recovery");
    assert_eq!(state(&pending)["row_drain"]["relevance"], "bounded");
    f.ensure_private();
    f.reopen();
    add_response(&path, 5);
    let stats = f.capture();
    assert!(
        stats["source_bytes"].as_u64().unwrap() < 1024 * 1024,
        "{stats}"
    );
    assert_eq!(f.speed()["complete"], 1);
    assert_eq!(&facts(&f)[..4], &expected);
    assert_eq!(cursor(&f)["next_record_index"], 5);
    assert_eq!(
        f.scalar::<i64>("SELECT count(*) FROM ledger_speed_identities"),
        5
    );
    assert_eq!(f.recover()["source_opens"], 0);
}
