use anyhow::Result;
use rusqlite::params;
use serde_json::json;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
};

pub const LEDGER: &str = ".codex-usage/usage-ledger.sqlite3";
pub const AT: &str = "2026-11-06T14:00:00+00:00";

// A new process per case avoids unsound environment changes in a test runner.
pub fn isolated(case: fn(&Path) -> Result<()>) -> Result<()> {
    if let Some(root) = std::env::var_os("FLEET_TEST_CHILD") {
        let scratch = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(root)?;
        return case(scratch.path());
    }
    let temp = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")?;
    let root = temp.path().canonicalize()?;
    let output = Command::new(std::env::current_exe()?)
        .args([
            "--exact",
            std::thread::current().name().unwrap(),
            "--include-ignored",
            "--nocapture",
        ])
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", &root)
        .env("TMPDIR", &root)
        .env("FLEET_TEST_CHILD", &root)
        .env("CODEX_USAGE_NATIVE_SANDBOX", &root)
        .output()?;
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "{} {}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    Ok(())
}

pub fn fixture(dir: &Path, host: &str) -> Result<PathBuf> {
    let path = dir.join(host).join(LEDGER);
    let mut db = usage_ledger::open_writer(&path)?;
    let tx = db.transaction()?;
    tx.execute_batch(&format!(r#"
        insert into ledger_sources values
            (10,'SECRET','/SECRET/file','SECRET','active','SECRET','SECRET',512,0,'{AT}',null,0,0,'','SECRET'),
            (20,'missing','/SECRET','','archived','','',100,0,'{AT}',null,1,1,'',''),
            (30,'gone','/SECRET','','active','','',100,0,'{AT}',null,1,0,'','');
        insert into ledger_generations values
            (100,10,'ok',1,'trusted',512,0,'','',2,'{AT}','{AT}'),
            (101,10,'old',2,'superseded',10,0,'','',1,'{AT}','{AT}'),
            (102,10,'new',3,'staging',10,0,'','',0,'{AT}',null),
            (201,20,'a',1,'staging',0,0,'','',0,'{AT}',null),
            (202,20,'b',2,'staging',0,0,'','',0,'{AT}',null);
        insert into ledger_projects values
            (34,'git:shared','Shared','["git:shared"]','SECRET'),
            (35,'tree:{host}','/SECRET/Café','["SECRET",""]','');
        insert into ledger_models values (33,'gpt-5');
        insert into ledger_tasks values
            ('{host}task','','root','SECRET',34,'/SECRET','{AT}','{AT}'),
            ('{host}child','{host}task','subagent','SECRET',35,'/SECRET','{AT}','{AT}');
        insert into ledger_contexts values
            (56,'SECRET','34','SECRET','SECRET','SECRET','high','default','["git:shared"]');
        insert into ledger_usage_events values
            (1,100,0,'{AT}',1793973600000000,'{host}task','{host}turn',33,56,'','root',100,30,4,600,50,700),
            (2,100,1,'{AT}',1793973600000000,'{host}child','{host}turn',33,56,'{host}task','subagent',11,3,2,99,6,110),
            (3,101,0,'{AT}',1793973600000000,'{host}task','SECRET',33,56,'','root',99,9,4,6,2,105);
        insert into ledger_image_events values
            (1,100,'{host}call','{AT}',1793973600000000,'{host}child','{host}task','subagent','{host}turn',34,
            'generate','succeeded',1,1024,null,'png','high','gpt-image-2','','gpt-image-2',
            '[{{"source":"response_usage","confidence":"exact","raw_identity":"gpt-image-2","prompt":"SECRET"}}]',
            '{{"text_input_tokens":11,"total_tokens":44,"blob":"SECRET"}}');
        insert into speed_recovery values (100,512,'SECRET','complete','',0,1793973600000000);
        insert into ledger_transitions values
            (1,'{host}task','tree:{host}','C:\SECRET\Café','git:shared','user@SECRET','{AT}',1,'["SECRET"]','["{host}child"]');
        insert into capture_runs (request_kind,started_at,completed_at,outcome,ledger_revision,stats_json,error)
            values ('test','{AT}','{AT}','success',1,'{{}}','SECRET'),('test','{AT}',null,'running',1,'{{}}','');
        insert into ledger_meta values ('image_backfill_state_v1','{{"status":"partial","tasks_total":2,"artifacts_total":3,
            "completed":["SECRET"],"unavailable":{{"SECRET":"SECRET"}},"checkpoint":"SECRET"}}');
    "#))?;
    let fact = json!({"task_id":format!("{host}task"),"response_id":format!("{host}response"),"turn_id":format!("{host}turn"),
        "record_index":0,"timestamp":AT,"model":"gpt-5","effort":"high","cli_version":"1.2.3",
        "usage":[100,30,4,600,50,700],"start_ms":100.5,"end_ms":500.0,"min_item_ms":30.0,
        "item_count":1,"reason":"","metric_version":1,"payload":"SECRET"});
    tx.execute(
        "insert into ledger_speed_facts values (100,0,?,1793973600000000,?,?,'')",
        params![format!("{host}response"), fact.to_string(), "a".repeat(64)],
    )?;
    tx.execute(
        "insert into ledger_speed_identities values (?,100,0,0)",
        [format!("{host}response")],
    )?;
    usage_ledger::advance(&tx)?;
    tx.commit()?;
    Ok(path)
}

pub fn stage(dir: &Path) -> Result<PathBuf> {
    for host in ["remote-a", "remote-b"] {
        let source = fixture(dir, &format!("input-{host}"))?;
        usage_fleet::write_export(
            &source,
            false,
            false,
            fs::File::create(dir.join(format!("{host}.json")))?,
        )?;
    }
    fixture(dir, "local")
}
