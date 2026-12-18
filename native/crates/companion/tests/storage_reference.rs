//! Development-only differential. Both implementations receive the same
//! synthetic JSONLs, but never share a profile, handles or SQLite cache.
use serde_json::{Value, json};
#[path = "../../../qualification/reference_process.rs"]
mod reference_process;
use std::{
    fs,
    io::Write,
    path::Path,
    thread,
    time::{Duration, Instant},
};
use usage_companion::Companion;
use usage_storage::Jobs;

const ORACLE: &str = r#"
import json, sys, time
from pathlib import Path
sys.path.insert(0, sys.argv[1])
from codex_usage.agent_jobs import HeavyIOLane
from codex_usage.agent_operations import OperationRegistry
from codex_usage.companion_contract import SelectionHandles
from codex_usage.companion_storage import CompanionStorage
home = Path.cwd()
lane = HeavyIOLane()
ops = OperationRegistry(lane)
service = CompanionStorage(home, lane, ops)
handles = SelectionHandles()
def query(kind, **kwargs):
    return service.query(dict(kind=kind, **kwargs), handles)
def run():
    start = query("storage_start", snapshot_id=page["snapshot_id"], tree_id=row["id"])
    job = start["data"]["job_id"]
    deadline = time.monotonic() + 5
    while time.monotonic() < deadline:
        result = query("storage_job", job_id=job)
        if result["data"]["completed_at"]:
            return result
        time.sleep(.002)
    raise AssertionError("worker timeout")
try:
    project = query("storage")["data"]["rows"][0]["project_id"]
    page = query("storage", project_ids=[project])
    row = page["data"]["rows"][0]
    results = [page, run(), run()]
    sessions = home / "sessions"
    with (sessions / "main.jsonl").open("ab") as f:
        f.write(sys.argv[2].encode())
    (sessions / "peer.jsonl").write_bytes(sys.argv[3].encode())
    results.append(run())
    (sessions / "child.jsonl").write_bytes(sys.argv[4].encode())
    results.append(run())
    (sessions / "main.jsonl").unlink()
    results.append(run())
    results.append(query("storage_job", job_id=results[1]["data"]["job_id"]))
    print(json.dumps(results))
finally:
    ops.cancel_all()
    lane.close()
"#;

fn native(home: &Path, append: &str, peer: &str, child: &str) -> Value {
    let service = Companion::default();
    let jobs = Jobs::default();
    let query = |q: Value| service.query(home, &Value::Null, &q, &jobs).unwrap();
    let all = query(json!({"kind":"storage"}));
    let project = &all["data"]["rows"][0]["project_id"];
    let page = query(json!({"kind":"storage","project_ids":[project]}));
    let run = || {
        let started = query(
            json!({"kind":"storage_start","snapshot_id":page["snapshot_id"],
            "tree_id":page["data"]["rows"][0]["id"]}),
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let result = query(json!({"kind":"storage_job","job_id":started["data"]["job_id"]}));
            if result["data"]["completed_at"] != "" {
                break result;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(2));
        }
    };
    let mut results = vec![page.clone(), run(), run()];
    let sessions = home.join("sessions");
    let main = sessions.join("main.jsonl");
    fs::OpenOptions::new()
        .append(true)
        .open(&main)
        .unwrap()
        .write_all(append.as_bytes())
        .unwrap();
    fs::write(sessions.join("peer.jsonl"), peer).unwrap();
    results.push(run());
    fs::write(sessions.join("child.jsonl"), child).unwrap();
    results.push(run());
    fs::remove_file(main).unwrap();
    results.push(run());
    results.push(query(
        json!({"kind":"storage_job","job_id":results[1]["data"]["job_id"]}),
    ));
    Value::Array(results)
}

// Check bindings before replacing per-process IDs and timestamps. Every
// other value, including progress, share and byte counts, must match.
fn normalize(mut trace: Value) -> Value {
    assert_eq!(trace[1], trace[6]);
    assert_eq!(trace[1]["data"]["result"]["counts"]["full_scans"], 1);
    assert_eq!(trace[2]["data"]["result"]["counts"]["files_unchanged"], 1);
    assert_eq!(trace[3]["data"]["result"]["counts"]["files_appended"], 1);
    assert!(
        trace[3]["data"]["result"]["tree"]["share"]
            .as_f64()
            .unwrap()
            < 1.
    );
    assert_eq!(trace[4]["data"]["error_code"], "selection_changed");
    assert_eq!(trace[5]["data"]["error_code"], "analysis_failed");
    let page = &mut trace[0];
    let token = page["snapshot_id"].take();
    let project = page["scope"]["project_ids"][0].take();
    assert!(
        chrono::DateTime::parse_from_rfc3339(page["observed_at"].take().as_str().unwrap()).is_ok()
    );
    let row = &mut page["data"]["rows"][0];
    let id = row["id"].take();
    let handle = id.as_str().unwrap();
    let label = row["label"].take();
    assert_eq!(label, format!("Tree {}", &handle[handle.len() - 6..]));
    assert_eq!(row["project_id"].take(), project);
    let mut jobs = std::collections::HashSet::new();
    for job in &mut trace.as_array_mut().unwrap()[1..6] {
        let data = &mut job["data"];
        let job_id = data["job_id"].take();
        assert!(jobs.insert(job_id.as_str().unwrap().to_owned()));
        assert_eq!(data["snapshot_id"].take(), token);
        assert_eq!(data["tree_id"].take(), id);
        for key in ["created_at", "completed_at"] {
            assert!(
                chrono::DateTime::parse_from_rfc3339(data[key].take().as_str().unwrap()).is_ok()
            );
        }
        if data["state"] == "completed" {
            let tree = &mut data["result"]["tree"];
            assert_eq!(tree["id"].take(), id);
            assert_eq!(tree["label"].take(), label);
            assert_eq!(tree["project_id"].take(), project);
        }
    }
    trace.as_array_mut().unwrap().pop();
    trace
}

#[test]
#[ignore = "set STORAGE_REFERENCE_PYTHON to the reference interpreter"]
fn companion_selected_trace_matches_python() {
    let root = tempfile::tempdir().unwrap();
    let oracle = root.path().join("oracle");
    let rust = root.path().join("native");
    let meta = |id: &str, repo: &str| {
        format!(
            "{}\n",
            json!({"type":"session_meta",
        "payload":{"id":id,"git":{"repository_url":format!("git@github.com:Test/{repo}.git")}}})
        )
    };
    let compact = format!(
        "{}\n",
        json!({"type":"compacted","payload":{"image_url":"data:image/png;base64,AAAA"}})
    );
    for home in [&oracle, &rust] {
        let sessions = home.join("sessions");
        fs::create_dir_all(&sessions).unwrap();
        fs::write(sessions.join("main.jsonl"), meta("main", "one") + &compact).unwrap();
        fs::write(sessions.join("excluded.jsonl"), meta("excluded", "two")).unwrap();
    }
    let append = compact + "{\"type\":";
    let peer = meta("peer", "one");
    let child = format!(
        "{}\n",
        json!({"type":"session_meta","payload":{"id":"child",
        "source":{"subagent":{"thread_spawn":{"parent_thread_id":"main"}}}}})
    );
    let result = reference_process::isolated(
        &oracle,
        &oracle,
        Some(std::env::var_os("STORAGE_REFERENCE_PYTHON").unwrap()),
    )
    .env("CODEX_HOME", &oracle)
    .current_dir(&oracle)
    .args(["-I", "-B", "-c", ORACLE])
    .arg(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../src")
            .canonicalize()
            .unwrap(),
    )
    .args([&append, &peer, &child])
    .output()
    .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let reference = normalize(serde_json::from_slice(&result.stdout).unwrap());
    assert_eq!(normalize(native(&rust, &append, &peer, &child)), reference);
}
