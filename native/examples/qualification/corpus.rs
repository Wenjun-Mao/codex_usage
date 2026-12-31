//! Qualification of the *staged executable*. Expectations come from the
//! synthetic input contract, not from calling a second collector or parser.
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Duration, Utc};
use rusqlite::{Connection, OpenFlags};
use std::path::Path;

const EVENTS: &str = "
    SELECT u.task_id,u.source_record_index,u.timestamp,u.timestamp_us,u.turn_id,
           u.input_tokens,u.cached_input_tokens,u.cache_write_input_tokens,
           u.output_tokens,u.reasoning_output_tokens,u.total_tokens,m.model_key,
           u.usage_role,u.parent_task_id,p.project_key,p.label,c.effort,
           c.collaboration_mode,c.cwd,s.path,c.repository_url,c.git_branch,c.project_aliases_json
    FROM ledger_usage_events u
    JOIN ledger_generations g USING(generation_id)
    JOIN ledger_sources s USING(source_id)
    JOIN ledger_models m USING(model_id)
    JOIN ledger_contexts c USING(context_id)
    JOIN ledger_projects p ON p.project_id=c.project_id
    WHERE g.status='trusted'
    ORDER BY u.task_id, u.source_record_index";

fn read_db(home: &Path) -> Result<Connection> {
    Ok(Connection::open_with_flags(
        home.join(".codex-usage/usage-ledger.sqlite3"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?)
}

pub fn verify(count: usize) -> Result<()> {
    ensure!((1000..=1002).contains(&count));
    let root = std::env::current_dir()?;
    let home = root.join("home");
    let db = read_db(&home)?;
    check_rows(&db, count, EVENTS, &root)?;
    if count == 1000 {
        // Read-only negative controls. Both still have the right total and row count.
        for (original, changed, error) in [
            (
                "u.cached_input_tokens,u.cache_write_input_tokens",
                "u.cache_write_input_tokens,u.cached_input_tokens",
                "event amount",
            ),
            ("m.model_key", "'gpt-6-astra'", "event context"),
        ] {
            let broken = EVENTS.replace(original, changed);
            let rejected = check_rows(&db, count, &broken, &root)
                .expect_err("accepted a corrupted projection");
            ensure!(
                rejected.to_string().starts_with(error),
                "unexpected rejection: {rejected}"
            );
        }
    }
    Ok(())
}

fn check_rows(db: &Connection, count: usize, query: &str, root: &Path) -> Result<()> {
    let home = root.join("home");
    let project = root.join("project");
    let alias = project.to_string_lossy().replace('\\', "/").to_lowercase();
    let mut query = db.prepare(query)?;
    let mut rows = query.query([])?;
    let base = "2026-10-08T12:00:00Z".parse::<DateTime<Utc>>()?;
    for task in 0..12 {
        let name = format!("packaged-{task:02}");
        let start = base - Duration::days(task % 2);
        let path = home.join(format!("sessions/rollout-{name}.jsonl"));
        for i in 0..count {
            let row = rows.next()?.context("missing retained event")?;
            let text = |n| row.get::<usize, String>(n);
            let integer = |n| row.get::<usize, i64>(n);
            let at = start + Duration::milliseconds(30_000 * i as i64 + 2001);
            ensure!(
                text(0)? == name
                    && integer(1)? == i as i64
                    && text(2)?.parse::<DateTime<Utc>>()? == at
                    && integer(3)? == at.timestamp_micros()
                    && text(4)? == format!("turn-{i}"),
                "event identity {name} {i}"
            );
            let amounts = (5..11).map(integer).collect::<rusqlite::Result<Vec<_>>>()?;
            ensure!(
                amounts == [100, 20, 5, 600, 200, 700],
                "event amount {name} {i}"
            );
            ensure!(
                text(11)?
                    == if i < 1000 {
                        "gpt-6.1-sol"
                    } else {
                        "gpt-6-astra"
                    }
                    && text(12)? == "root"
                    && text(13)?.is_empty()
                    && text(14)? == "https://example.invalid/synthetic"
                    && text(15)? == "synthetic"
                    && text(16)? == "medium"
                    && text(17)?.is_empty()
                    && Path::new(&text(18)?) == project
                    && Path::new(&text(19)?) == path
                    && text(20)? == "https://example.invalid/synthetic"
                    && text(21)?.is_empty(),
                "event context {name} {i}"
            );
            let aliases: Vec<String> = serde_json::from_str(&text(22)?)?;
            ensure!(
                aliases.as_slice() == [alias.as_str()],
                "event aliases {name} {i}"
            );
        }
    }
    ensure!(rows.next()?.is_none(), "extra retained events");
    Ok(())
}

// This *only* transforms a newly created synthetic ledger. Never accept
// a path to an existing database, even when re-running a failed check.
pub fn seed(mode: &str, now: Option<String>) -> Result<()> {
    let root = std::env::current_dir()?;
    let home = root.join(if mode == "legacy" { ".codex" } else { "codex" });
    let sessions = home.join("sessions");
    ensure!(home.symlink_metadata()?.is_dir() && sessions.symlink_metadata()?.is_dir());
    let private = home.join(".codex-usage");
    std::fs::create_dir(&private)?;
    let mut db = usage_ledger::open_writer(&private.join("usage-ledger.sqlite3"))?;
    usage_ingest::capture(&mut db, &home, false)?;
    let (rows, total, output): (i64, i64, i64) = db.query_row(
        "select count(*),sum(total_tokens),sum(output_tokens) from ledger_usage_events",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    match mode {
        "legacy" => {
            ensure!((rows, total, output) == (21, 14120, 12020));
            pre_speed(&mut db)?;
        }
        "desktop" => {
            ensure!(rows == 13 * 12 * 3 * 4);
            let tx = db.transaction()?;
            crate::breakdown::quota(&tx, "main", now.context("fixture clock")?.parse()?)?;
            usage_ledger::advance(&tx)?;
            tx.commit()?;
        }
        "timing" => {
            ensure!(rows == 3 * (6 * 20 + 2 * 8));
            usage_signals::recover(&mut db, &home)?;
        }
        _ => anyhow::bail!("unknown seed fixture"),
    }
    Ok(())
}

fn pre_speed(db: &mut Connection) -> Result<()> {
    let tx = db.transaction()?;
    let triggers = tx
        .prepare(
            "select name from sqlite_schema where type='trigger' and name glob 'codex_writer_*'",
        )?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    ensure!(!triggers.is_empty());
    for name in triggers {
        ensure!(name.bytes().all(|x| x.is_ascii_alphanumeric() || x == b'_'));
        tx.execute(&format!("drop trigger {name}"), [])?;
    }
    // A pre-speed writer cannot issue a current Rust checkpoint receipt.
    // Leaving one after removing speed fields would (correctly) indicate tampering.
    tx.execute_batch("
        delete from schema_meta where key glob 'native-*';
        delete from ledger_meta where key='accounting_writer_epoch';
        update parser_checkpoints set state_json=json_remove(state_json,'$.speed_state','$.row_drain');
        drop table ledger_speed_identities;
        drop table ledger_speed_facts;
        drop table speed_recovery;
        drop table speed_report_cache;
        drop table speed_html_cache;
        drop table speed_cache_facts;
        drop table speed_cache_tools;
        drop table speed_cache_uncertain_tools;
        drop table speed_cache_dirty;
        update ledger_meta set value='5' where key='schema_version';
        update schema_meta set value='10' where key='schema_version';")?;
    tx.commit()?;
    Ok(())
}
