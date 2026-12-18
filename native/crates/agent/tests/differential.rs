#![cfg(unix)]

mod common;

use common::{Fixture, until};
use std::{path::Path, process::Command};

// Optional source-to-source comparison. No interpreter is needed to build,
// test or ship the collector. -I -B -S avoids user imports and bytecode writes.
#[test]
#[ignore = "requires the repository's test-only Python oracle"]
fn legacy_wire_and_lock_compatibility() {
    let f = Fixture::new();
    let server = f.launch(&[
        "--parent-pid",
        &std::process::id().to_string(),
        "--launch-id",
        &"e".repeat(48),
    ]);
    let mut wire = server.connect();
    // The fixture backend never writes after startup. Compare both servers
    // at the same idle boundary, not during a pending background checkpoint.
    until(|| {
        let (code, status) = wire.get("/v1/status");
        code == 200
            && status["capture_running"] == false
            && status["storage_maintenance"]["pending"] == false
    });
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .unwrap();
    let scratch = f.settings.parent().unwrap().parent().unwrap();
    let oracle = Command::new(repo.join(".venv/bin/python"))
        .args(["-I", "-B", "-S", "-c", include_str!("legacy_oracle.py")])
        .arg(repo.join("src"))
        .current_dir(scratch)
        .env_clear()
        .env("HOME", scratch)
        .env("CODEX_HOME", &f.home)
        .env("CODEX_USAGE_DATA_DIR", f.settings.parent().unwrap())
        .env("TMPDIR", scratch)
        .env("NO_PROXY", "*")
        .output()
        .unwrap();
    assert!(
        oracle.status.success(),
        "{}",
        String::from_utf8_lossy(&oracle.stderr)
    );
    server.stop();
}
