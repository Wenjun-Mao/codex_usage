//! Optional development oracle, never linked into the storage library.
//! Run with STORAGE_REFERENCE_PYTHON=<absolute path> cargo test -p usage-storage --test reference -- --ignored
mod support;
use serde_json::{Value, json};
#[path = "../../../qualification/reference_process.rs"]
mod reference_process;
use std::path::Path;
use support::*;
use usage_storage::{analyze, snapshot};

const REFERENCE: &str = r#"
import json, sys
from pathlib import Path
sys.path.insert(0,sys.argv[1])
from codex_usage.storage_analysis import analyze_storage_tree
from codex_usage.storage_context import load_storage_context
from codex_usage.storage_cli_reporting import storage_snapshot_payload
home=Path.cwd()
params=dict(session_dirs=[home/'sessions',home/'archived_sessions'], cache_database_path=home/'oracle'/'reference.sqlite3')
def snapshot(keys):
    return storage_snapshot_payload(load_storage_context(**params).insights.filter_projects(keys))
before=snapshot([])
filtered=snapshot(['Org/REPO'])
summary=analyze_storage_tree('root',max_workers=1,**params).to_dict()
print(json.dumps([before,filtered,summary,snapshot([])]))
"#;

fn compare(h: &Path) {
    let py = std::env::var_os("STORAGE_REFERENCE_PYTHON").expect("Path to the reference Python");
    let result = reference_process::isolated(h, h, Some(py))
        .env("CODEX_HOME", h)
        .current_dir(h)
        .args(["-I", "-B", "-c", REFERENCE])
        .arg(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../../src")
                .canonicalize()
                .unwrap(),
        )
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let oracle: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(snapshot(h, &[]).unwrap(), oracle[0]);
    assert_eq!(snapshot(h, &["Org/REPO".into()]).unwrap(), oracle[1]);
    let native = analyze(h, "root").unwrap();
    assert_eq!(native["analysis"], oracle[2]);
    assert_eq!(snapshot(h, &[]).unwrap(), oracle[3]);
    assert!(db(h).exists());
}

#[test]
#[ignore = "optional Python reference differential, disposable roots only"]
fn python_schema_and_checkpoint_parity() {
    let temp = home();
    let h = temp.path();
    let p = task(
        h,
        "sessions/2026/one",
        json!({"id":"root","git":{"repository_url":"git@github.com:Org/Repo.git"}}),
    );
    append(
        &p,
        format!(
            "{{\"type\":\"compacted\",\"payload\":{{\"image_url\":\"data:image/{}\",\"url\": \"data:application/pdf\"}}}}\n",
            "x".repeat(400_000)
        ),
    );
    task(h, "sessions/two", json!({"id":"two"}));
    task(h, "archived_sessions/copy", json!({"id":"two"}));
    task(
        h,
        "sessions/guardian",
        json!({"id":"sub","source":{"subagent":{"other":"guardian"}},"session_id":"two"}),
    );
    for (id, parent) in [
        ("subsub", "sub"),
        ("missing", "nobody"),
        ("A", "B"),
        ("B", "A"),
    ] {
        task(
            h,
            &format!("sessions/{id}"),
            json!({"id":id,"source":{"subagent":{"thread_spawn":{"parent_thread_id":parent}}}}),
        );
    }
    std::fs::write(h.join("sessions/bad.jsonl"), "unclassified\n").unwrap();
    std::fs::write(
        h.join("session_index.jsonl"),
        "{\"id\":\"root\",\"thread_name\":\"Example\"}\n",
    )
    .unwrap();
    compare(h);
    compare(h);
    append(&p, "{\"type\":\"compacted\"}");
    compare(h);
    append(&p, "\n");
    compare(h);
    append(&p, "{bad}\n");
    compare(h);
}
