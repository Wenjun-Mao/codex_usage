//! Optional source oracle. The shipped CLI and default test suite have no
//! interpreter dependency. Run with cargo test -p usage-cli --test differential -- --ignored
mod common;
#[path = "checks/report_oracle.rs"]
mod report_oracle;
use common::*;
use serde_json::Value;
#[path = "../../../qualification/reference_process.rs"]
mod reference_process;
use std::path::Path;

fn oracle(f: &Fixture, args: &[&str]) -> String {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .unwrap();
    let result = reference_process::isolated(&f.home, f.dir.path(), None)
        .current_dir(&f.home)
        .env("CODEX_HOME", &f.home)
        .env("CODEX_USAGE_DATA_DIR", f.dir.path().join("python-settings"))
        .env("CODEX_USAGE_CACHE_DIR", f.dir.path().join("python-cache"))
        .args([
            "-I",
            "-B",
            "-c",
            r#"
import sys
sys.path.insert(0,sys.argv.pop(1))
from codex_usage.cli import main
sys.exit(main(sys.argv[1:]))
"#,
        ])
        .arg(repo.join("src"))
        .args(args)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    python_text(String::from_utf8(result.stdout).unwrap())
}

// Undo exactly one Windows text-stream translation. CSV's explicit CRLF
// becomes CRCRLF in a CPython text stream and must compare as CRLF.
fn python_text(text: String) -> String {
    if cfg!(windows) {
        text.replace("\r\n", "\n")
    } else {
        text
    }
}

fn compare(f: &Fixture, args: &[&str]) {
    let legacy = oracle(f, args);
    if args.contains(&"--json") {
        let normalize = |data: &str| {
            let mut v = serde_json::from_str::<Value>(data).unwrap();
            v.as_object_mut().unwrap().shift_remove("generated_at");
            v.sort_all_objects();
            v
        };
        assert_eq!(
            normalize(&f.json(args).to_string()),
            normalize(&legacy),
            "{args:?}"
        );
    } else {
        assert_eq!(f.ok(args), legacy, "{args:?}");
    }
}

#[test]
#[ignore = "requires the local Python reference environment"]
fn summary_threads_transitions() {
    let f = Fixture::new();
    priced(&f);
    f.seed("second", "/repo/second", 555, true);
    moved(&f);
    write(
        &f.file("unknown", false),
        &[
            serde_json::json!({"type":"session_meta","timestamp":"2026-05-01T00:00:00Z","payload":{
            "id":"unknown","cwd":"/repo/name,with,commas"}}),
            turn("t1", "unlisted"),
            token("2026-05-01T00:00:01Z", 123),
        ],
    );
    for by in ["day", "hour", "project", "session", "model"] {
        compare(
            &f,
            &[
                "summary",
                "--timezone",
                "America/Toronto",
                "--range",
                "all",
                "--by",
                by,
                "--json",
            ],
        );
    }
    for output in ["--csv", "--json"] {
        compare(
            &f,
            &["summary", "--by", "project", "--range", "all", output],
        );
    }
    compare(&f, &["summary", "--by", "model", "--range", "all"]);
    compare(
        &f,
        &[
            "summary",
            "--range",
            "all",
            "--project-key",
            "example/moved",
            "--json",
        ],
    );
    compare(&f, &["transitions", "suggest", "--json"]);
    compare(&f, &["threads", "--json"]);
    compare(&f, &["threads", "--project-key", "example/moved"]);
}

#[test]
#[ignore = "requires the local Python reference environment"]
fn storage_snapshot() {
    let f = Fixture::new();
    f.seed("a", "/repo/demo", 50, false);
    f.seed("b", "/repo/other", 250, true);
    compare(&f, &["storage", "snapshot", "--json"]);
    compare(&f, &["storage", "snapshot"]);
}
