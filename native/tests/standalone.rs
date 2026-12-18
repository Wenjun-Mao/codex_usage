//! Real executables, no developer home, no services, no inherited probe.
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

const AGENT: &str = env!("CARGO_BIN_EXE_codex-usage-agent");
const MAINT: &str = env!("CARGO_BIN_EXE_codex-usage-maintain");
const CLI: &str = env!("CARGO_BIN_EXE_codex-usage");

fn command(exe: &str) -> Command {
    let mut c = Command::new(exe);
    c.env_clear();
    for k in ["SystemRoot", "WINDIR", "TMPDIR", "TEMP", "TMP"] {
        if let Some(v) = std::env::var_os(k) {
            c.env(k, v);
        }
    }
    c
}

fn scope(exe: &str, root: &Path) -> Command {
    let mut c = command(exe);
    let ambient = root.parent().unwrap().join("not-owned");
    c.env(usage_profile::PROFILE, root)
        .env("HOME", &ambient)
        .env("CODEX_HOME", &ambient)
        .env("CODEX_USAGE_DATA_DIR", &ambient);
    c
}

fn ok(output: Output) -> Result<Vec<u8>> {
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(output.stdout)
}

#[test]
fn independent_cli_agent_and_maintenance_share_only_an_admitted_home() -> Result<()> {
    let parent = tempfile::tempdir()?;
    let here = usage_profile::canonical(parent.path())?;
    let root = here.join("isolated");
    let home = root.join(".codex");
    let init = || {
        command(MAINT)
            .args(["init-profile", "--root"])
            .arg(&root)
            .output()
    };
    let registration: Value = serde_json::from_slice(&ok(init()?)?)?;
    assert_eq!(registration["codex_home"], json!(home));
    assert!(!init()?.status.success());
    assert!(
        !scope(AGENT, &root)
            .args(["--set-codex-home"])
            .arg(here.join("not-owned"))
            .output()?
            .status
            .success()
    );
    assert!(
        !scope(AGENT, &root)
            .env(usage_profile::TEMP, &root)
            .arg("--capture-once")
            .output()?
            .status
            .success()
    );
    let marker = root.join(".codex-usage-profile");
    assert!(
        !scope(AGENT, &root)
            .arg("--settings-file")
            .arg(&marker)
            .arg("--capture-once")
            .output()?
            .status
            .success()
    );
    let at = "2026-12-14T20:30:00Z";
    let seed = [
        json!({"type":"session_meta","timestamp":at,"payload":{"id":"owned","cwd":root.join("project")}}),
        json!({"type":"turn_context","timestamp":at,"payload":{"turn_id":"a","model":"gpt-6.3-astra"}}),
        json!({"type":"event_msg","timestamp":at,"payload":{"type":"token_count","info":{"total_token_usage":{
            "input_tokens":170,"output_tokens":17,"total_tokens":187}}}}),
    ];
    let file = home.join("sessions/rollout-owned.jsonl");
    let content = seed.iter().map(|v| format!("{v}\n")).collect::<String>();
    fs::write(&file, &content)?;
    let db = home.join(".codex-usage/usage-ledger.sqlite3");
    for _ in 0..2 {
        ok(scope(AGENT, &root).arg("--capture-once").output()?)?;
        let conn = usage_ledger::open_reader(&db)?;
        let total:i64=conn.query_row("select sum(total_tokens) from ledger_usage_events join ledger_generations using(generation_id) where status='trusted'",[],|r|r.get(0))?;
        assert_eq!(total, 187);
    }
    let verify = ok(scope(MAINT, &root)
        .args(["integrity-check", "--ledger"])
        .arg(&db)
        .output()?)?;
    assert_eq!(
        serde_json::from_slice::<Value>(&verify)?["integrity_check"],
        "ok"
    );
    let summary = ok(scope(CLI, &root)
        .args(["summary", "--range", "all", "--json"])
        .output()?)?;
    assert!(
        serde_json::from_slice::<Value>(&summary)?
            .to_string()
            .contains("187")
    );
    let report = || {
        scope(CLI, &root)
            .args(["report", "--range", "all"])
            .output()
    };
    ok(report()?)?;
    let html = fs::read_to_string(root.join("exports/report.html"))?;
    assert!(html.contains("gpt-6.3-astra") && html.contains("187"));
    assert!(!report()?.status.success());
    assert!(
        !scope(CLI, &root)
            .args(["report", "--output"])
            .arg(root.join("settings/settings.json"))
            .output()?
            .status
            .success()
    );
    assert_eq!(fs::read_to_string(file)?, content);
    assert!(!here.join("not-owned").exists());
    Ok(())
}

#[test]
fn implicit_local_days_use_the_event_offset_not_the_current_one() -> Result<()> {
    let parent = tempfile::tempdir()?;
    let root = usage_profile::canonical(parent.path())?.join("calendar");
    ok(command(MAINT)
        .args(["init-profile", "--root"])
        .arg(&root)
        .output()?)?;
    let home = root.join(".codex/sessions");
    for (id, date) in [("winter", "2026-01-12"), ("summer", "2026-07-12")] {
        let at = format!("{date}T04:30:00Z");
        let header = json!({"type":"session_meta","timestamp":at,"payload":{"id":id,"cwd":root}});
        let usage = json!({"type":"event_msg","timestamp":at,"payload":{"type":"token_count",
            "info":{"total_token_usage":{"input_tokens":100,"total_tokens":100,"output_tokens":0}}}});
        fs::write(
            home.join(format!("rollout-{id}.jsonl")),
            format!("{header}\n{usage}\n"),
        )?;
    }
    let summary = |zone: &[&str]| -> Result<String> {
        let mut cmd = scope(CLI, &root);
        cmd.env("TZ", "America/Toronto")
            .args(["summary", "--range", "all", "--csv"])
            .args(zone);
        Ok(String::from_utf8(ok(cmd.output()?)?)?)
    };
    let implicit = summary(&[])?;
    assert_eq!(implicit, summary(&["--timezone", "America/Toronto"])?);
    assert!(implicit.contains("\n2026-01-11,") && implicit.contains("\n2026-07-12,"));
    let fixed = summary(&["--timezone", "Etc/GMT+5"])?;
    assert!(fixed.contains("\n2026-07-11,"));
    Ok(())
}

#[test]
fn saved_peer_export_reads_only_a_committed_success_and_never_captures() -> Result<()> {
    use std::io::Read;

    const FLEET: &str = env!("CARGO_BIN_EXE_codex-usage-fleet");
    const SEND: [&str; 3] = ["export", "--saved", "--gzip"];
    let parent = tempfile::tempdir()?;
    let root = usage_profile::canonical(parent.path())?.join("peer");
    ok(command(MAINT)
        .args(["init-profile", "--root"])
        .arg(&root)
        .output()?)?;
    let export = || scope(FLEET, &root).args(SEND).output();
    let refused = |out: Output| {
        assert!(!out.status.success() && out.stdout.is_empty());
        assert!(!String::from_utf8_lossy(&out.stderr).contains(root.to_str().unwrap()));
    };
    refused(export()?);
    let home = root.join(".codex");
    let db = home.join(".codex-usage/usage-ledger.sqlite3");
    assert!(!db.exists());
    let at = "2026-12-01T11:30:00Z";
    let task = "never-emit-raw-id";
    let seed = [
        json!({"type":"session_meta","timestamp":at,"payload":{"id":task,"cwd":root.join("demo")}}),
        json!({"type":"turn_context","timestamp":at,"payload":{"turn_id":"one","model":"gpt-6.3-astra"}}),
        json!({"type":"event_msg","timestamp":at,"payload":{"type":"token_count","info":{"total_token_usage":{
            "input_tokens":90,"output_tokens":17,"total_tokens":107}}}}),
    ];
    let file = home.join("sessions/rollout-owned.jsonl");
    fs::write(
        &file,
        seed.iter()
            .map(|row| format!("{row}\n"))
            .collect::<String>(),
    )?;
    ok(scope(AGENT, &root).arg("--capture-once").output()?)?;
    fs::remove_file(&file)?;
    let before = ok(export()?)?;
    let mut json = String::new();
    flate2::read::GzDecoder::new(before.as_slice()).read_to_string(&mut json)?;
    let data: Value = serde_json::from_str(&json)?;
    assert_eq!(data["capture"][1], "success");
    assert_eq!(data["tables"]["usage"][0][15], 107);
    assert!(!json.contains(task) && !json.contains("rollout-owned"));
    assert_eq!(data["tables"]["usage"].as_array().unwrap().len(), 1);
    refused(
        scope(FLEET, &root)
            .args(SEND)
            .arg("--database")
            .arg(&db)
            .output()?,
    );
    refused(
        scope(FLEET, &root)
            .args(SEND)
            .env(usage_profile::TEMP, &root)
            .output()?,
    );
    let mut writer = usage_ledger::open_writer(&db)?;
    let rev = usage_ledger::revision(&writer)?;
    let tx = writer.transaction()?;
    assert_eq!(
        tx.execute("update capture_runs set outcome='failed'", [])?,
        1
    );
    assert_eq!(ok(export()?)?, before);
    tx.rollback()?;
    assert_eq!(usage_ledger::revision(&writer)?, rev);
    assert_eq!(ok(export()?)?, before);
    writer.execute("update capture_runs set outcome='failed'", [])?;
    refused(export()?);
    Ok(())
}
