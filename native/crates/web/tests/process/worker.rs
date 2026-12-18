//! Standalone test harness so each child can exercise the actual one-shot
//! entry point with a clean environment and no test runner text on stdout.
use anyhow::{Context, Result, ensure};
use chrono::{Duration, SecondsFormat, Utc};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::Write,
    path::PathBuf,
    process::{Command, Output, Stdio},
};

const MAC: &str = "snapshot-11111111111111111111111111111111";
const OTHER: &str = "snapshot-22222222222222222222222222222222";
const ALL: &str = "fleet-33333333333333333333333333333333/all";
const HOST: &str = "fleet-33333333333333333333333333333333/remote-a";
const LEDGER: &str = ".codex-usage/usage-ledger.sqlite3";
const ROOT: &str = "CODEX_USAGE_NATIVE_SANDBOX";
const STAMP: &str = "2020-01-01T00:00:00+00:00";

struct Fixture {
    root: tempfile::TempDir,
    state: PathBuf,
    source: PathBuf,
}

impl Fixture {
    fn new() -> Result<Self> {
        let root = tempfile::tempdir()?;
        let state = root.path().join("review state");
        for name in [MAC, OTHER, ALL, HOST] {
            fs::create_dir_all(state.join(name))?;
        }
        let source = root.path().join("source #1.sqlite3");
        let db = usage_ledger::open_writer(&source)?;
        db.execute_batch(
            "INSERT INTO ledger_projects VALUES
          (1,'p','Project','[\"private-alias\"]','private-repo'),
          (2,'a','A & B','[]','');
          INSERT INTO capture_runs
            (request_kind,started_at,completed_at,outcome,ledger_revision,stats_json,error)
          VALUES ('manual','2020-01-01','2020-01-01T00:00:00+00:00','success',0,'{}','');",
        )?;
        Ok(Self {
            root,
            state,
            source,
        })
    }

    fn command(&self) -> Result<Command> {
        let mut cmd = Command::new(env::current_exe()?);
        cmd.env_clear()
            .env(ROOT, self.root.path())
            .env("HOME", &self.state)
            .env("TMPDIR", &self.state)
            .current_dir(self.root.path())
            .arg("--worker")
            .arg(&self.state)
            .arg(&self.source);
        Ok(cmd)
    }

    fn invoke(&self, body: Value) -> Result<Value> {
        let out = execute(self.command()?, body)?;
        ensure!(
            out.status.success(),
            "worker failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        Ok(serde_json::from_slice(&out.stdout)?)
    }

    fn get(&self, generation: &str, path: &str) -> Result<Value> {
        self.invoke(json!({"operation":"query","generation":generation,"path":path}))
    }

    fn db(&self, generation: &str) -> PathBuf {
        self.state.join(generation).join(LEDGER)
    }
}

fn execute(mut command: Command, body: Value) -> Result<Output> {
    let mut worker = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let write = worker
        .stdin
        .take()
        .unwrap()
        .write_all(body.to_string().as_bytes());
    let result = worker.wait_with_output()?;
    if result.status.success() {
        write?;
    }
    Ok(result)
}

fn reject(command: Command, body: Value) -> Result<()> {
    let out = execute(command, body)?;
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    Ok(())
}

fn markers(f: &Fixture) -> Result<()> {
    let backup = json!({"operation":"backup","generation": MAC});
    let mut no_root = f.command()?;
    no_root.env_remove(ROOT);
    reject(no_root, backup.clone())?;
    let mut wrong = f.command()?;
    wrong.env(ROOT, &f.state);
    reject(wrong, backup.clone())?;
    reject(f.command()?, json!({"operation":"backup","generation":ALL}))?;
    let copied = f.invoke(backup)?;
    assert_eq!(copied["capturedAt"], STAMP);
    let db = usage_ledger::open_writer(&f.source)?;
    db.execute_batch(
        "INSERT INTO capture_runs
        (request_kind,started_at,completed_at,outcome,ledger_revision,stats_json,error)
        VALUES ('manual','2020-01-02','2020-01-02T00:00:00Z','failed',0,'{}','offline');",
    )?;
    let same =
        f.invoke(json!({"operation":"backup","generation":OTHER,"prior":copied["signature"]}))?;
    assert_eq!(
        same,
        json!({"unchanged":true,"capturedAt":STAMP,"captureFailed":true})
    );
    assert!(!f.db(OTHER).exists());
    let recovered = f.invoke(json!({"operation":"capture-receipt","generation":MAC}))?;
    assert_eq!(recovered, json!({"capturedAt":STAMP,"captureFailed":false}));
    let status = f.get(MAC, "/v1/status")?;
    assert_eq!(status["last_capture_at"], STAMP);
    assert_eq!(status["last_capture_outcome"], "success");
    assert_eq!(status["ledger_revision"], copied["signature"][2]);
    assert_eq!(
        f.get(MAC, "/v1/projects")?,
        json!([
            {"project_key":"a","project_label":"A & B"},{"project_key":"p","project_label":"Project"}
        ])
    );
    Ok(())
}

fn with_action(base: &str, key: &str, action: &Value) -> String {
    let encoded = url::form_urlencoded::Serializer::new(String::new())
        .append_pair(key, &action.to_string())
        .finish();
    format!("{base}&{encoded}")
}

fn advance(f: &Fixture, name: &str) -> Result<()> {
    let writer = usage_ledger::open_writer(&f.db(name))?;
    let tx = writer.unchecked_transaction()?;
    usage_ledger::advance(&tx)?;
    tx.commit()?;
    Ok(())
}

fn shared(f: &Fixture) -> Result<()> {
    for name in [HOST, ALL] {
        drop(usage_ledger::open_writer(&f.db(name))?);
    }
    for name in [MAC, HOST] {
        reject(
            f.command()?,
            json!({"generation":name,"operation":"query","path":"/v1/shared-allowance"}),
        )?;
    }
    let stamp = Utc::now() - Duration::minutes(58);
    let when = stamp.to_rfc3339_opts(SecondsFormat::Secs, false);
    let db = usage_ledger::open_writer(&f.db(ALL))?;
    db.execute(
        "INSERT INTO quota_reads VALUES (1,null,?1,'pro',null,'')",
        [&when],
    )?;
    db.execute(
        "INSERT INTO quota_observations VALUES
        ('a',?1,?1,1,'codex','primary','pro',20,300,?2,null,null)",
        (&when, stamp.timestamp() + 7200),
    )?;
    db.execute(
        "INSERT INTO quota_provenance VALUES ('a','read:1','live')",
        [],
    )?;
    // Simulate a retained combined generation without a usable epoch.
    db.execute("DELETE FROM dashboard_preparation_state", [])?;
    drop(db);
    let panel = f.get(ALL, "/v1/shared-allowance?project_key=ignored&range=today")?;
    let html = panel["html"].as_str().context("missing panel")?;
    assert!(html.starts_with("<section class=\"card plan-allowance\""));
    assert!(html.contains("Account-wide \u{b7} unaffected by project and date filters."));
    assert!(html.contains("Load allowance history"));
    assert_eq!(panel["navigation"]["deferred"], true);
    let from = panel["reuse"]["from"]
        .as_f64()
        .context("missing reuse clock")?;
    let now = chrono::DateTime::from_timestamp(from as i64, 0).unwrap();
    let tz = chrono_tz::America::Toronto;
    let tomorrow = now.with_timezone(&tz).date_naive().succ_opt().unwrap();
    let midnight = usage_query::midnight(tz, tomorrow)?.timestamp();
    let expected = midnight.min(stamp.timestamp() + 3600) as f64;
    assert_eq!(panel["presentationUntil"].as_f64(), Some(expected));
    assert_eq!(panel["reuse"]["until"].as_f64(), Some(expected));
    let action = &panel["navigation"]["actions"][0];
    let base = "/v1/shared-allowance?allowance_history=requested";
    let path = with_action(base, "allowance_action", action);
    let history = f.get(ALL, &path)?;
    assert!(history.get("reuse").is_none());
    assert!(history["navigation"]["scope"].is_string());
    assert_ne!(history["navigation"]["scope"], action["scope"]);
    assert!(
        !history["html"]
            .as_str()
            .unwrap()
            .contains("Load allowance history")
    );
    let detail = &history["navigation"]["actions"][1];
    assert!(detail["scope"].is_string());
    let selected = f.get(ALL, &with_action(base, "allowance_action", detail))?;
    assert_eq!(selected["navigation"]["state"], detail["state"]);
    let mut fake = action.clone();
    fake["state"]["period_page"] = json!(22);
    reject(
        f.command()?,
        json!({"generation":ALL,"operation":"query",
        "path":with_action(base,"allowance_action",&fake)}),
    )?;
    advance(f, ALL)?;
    assert_eq!(
        f.get(ALL, &path)?,
        json!({"scope_error":"allowance_scope_expired"})
    );
    Ok(())
}

fn report(f: &Fixture) -> Result<()> {
    let path = "/v1/report?range=all&theme=night";
    let report = f.get(MAC, path)?;
    for key in [
        "status",
        "report_scope",
        "html",
        "ledger_revision",
        "cache_hit",
        "elapsed_seconds",
        "allowance_navigation",
        "breakdown_navigation",
        "speed_navigation",
    ] {
        ensure!(report.get(key).is_some(), "missing {key}");
    }
    assert_eq!(report["report_scope"]["timezone"], "America/Toronto");
    assert_eq!(report["allowance_navigation"]["deferred"], true);
    let action = &report["allowance_navigation"]["actions"][0];
    let requested = with_action(
        "/v1/report?range=all&allowance_history=requested",
        "allowance_action",
        action,
    );
    let loaded = f.get(MAC, &requested)?;
    assert_ne!(loaded["allowance_navigation"]["scope"], action["scope"]);
    assert!(loaded["allowance_navigation"]["scope"].is_string());
    let chart = &report["breakdown_navigation"]["actions"][0];
    assert!(chart["scope"].is_string());
    let chart_path = with_action(path, "breakdown_action", chart);
    let chart_report = f.get(MAC, &chart_path)?;
    assert_eq!(
        chart_report["breakdown_navigation"]["state"],
        chart["state"]
    );
    // Even identical contents (including a real issued receipt) in a new
    // generation do not grant the previous home's command authority.
    let other = f.db(OTHER);
    fs::create_dir(other.parent().unwrap())?;
    let original = usage_ledger::open_reader(&f.db(MAC))?;
    original.backup("main", &other, None::<fn(rusqlite::backup::Progress)>)?;
    drop(original);
    assert_eq!(
        f.get(OTHER, &chart_path)?,
        json!({"scope_error":"breakdown_scope_expired"})
    );
    assert_eq!(
        f.get(OTHER, &requested)?,
        json!({"scope_error":"allowance_scope_expired"})
    );
    advance(f, MAC)?;
    assert_eq!(
        f.get(MAC, &requested)?,
        json!({"scope_error":"allowance_scope_expired"})
    );
    assert_eq!(
        f.get(MAC, &chart_path)?,
        json!({"scope_error":"breakdown_scope_expired"})
    );
    let source = usage_ledger::open_reader(&f.source)?;
    assert_eq!(
        source.query_row("select count(*) from rendered_reports", [], |r| r
            .get::<_, i64>(0))?,
        0
    );
    drop(source);
    fs::rename(&f.source, f.root.path().join("unavailable.sqlite3"))?;
    assert_eq!(f.get(MAC, "/v1/status")?["last_capture_at"], STAMP);
    Ok(())
}

fn main() -> Result<()> {
    let mut args = env::args_os();
    if args.nth(1).is_some_and(|a| a == "--worker") {
        let argv = std::iter::once("worker".into()).chain(args).collect();
        std::process::exit(usage_web::run(argv)?);
    }
    let f = Fixture::new()?;
    markers(&f)?;
    shared(&f)?;
    report(&f)?;
    println!("Review worker subprocess tests passed");
    Ok(())
}
