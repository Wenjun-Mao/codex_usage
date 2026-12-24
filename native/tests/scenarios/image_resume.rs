//! Verify scheduling through the real service, not by calling recovery in a loop.
use super::{Profile, TIME, compressed, token, turn};
use anyhow::{Result, ensure};
use serde_json::json;
use std::{
    fs, thread,
    time::{Duration, Instant},
};

fn history(p: &Profile, count: usize) -> Result<()> {
    let mut files = Vec::new();
    for i in 0..count {
        let id = format!("abcde111-abcd-4abc-8abc-{i:012}");
        let path = p
            .home
            .join("sessions")
            .join(format!("rollout-2026-12-17T12-00-00-{id}.jsonl"));
        let dir = p.home.join("generated_images").join(&id);
        fs::create_dir_all(&dir)?;
        let item = format!("exec-abcdef01-1234-4567-89ab-{i:012}");
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend(512_u32.to_be_bytes());
        png.extend(768_u32.to_be_bytes());
        fs::write(dir.join(format!("{item}.png")), png)?;
        let header = json!({"type":"session_meta","timestamp":TIME,"payload":{"id":id,"cwd":"D:\\Projects\\Demo"}});
        let clip = json!({"type":"event_msg","timestamp":TIME,"payload":{
            "type":"item_completed","thread_id":id,"turn_id":"test",
            "item":{"type":"Extension","kind":"image_gen.generation","id":item,"status":"completed",
                    "result":"private","inputImages":[]}}});
        fs::write(
            &path,
            format!(
                "{header}\n{}\n{}\n{clip}\n",
                turn(1, "gpt-6.3-astra"),
                token(2, 100)
            ),
        )?;
        files.push(path);
    }
    let mut db = usage_ledger::open_writer(&p.db)?;
    usage_ingest::capture(&mut db, &p.home, false)?;
    for path in files {
        compressed::archive(&path);
    }
    db.execute_batch(
        "DELETE FROM image_operations;
        DELETE FROM ledger_image_events;
        DELETE FROM ledger_meta WHERE key LIKE 'native-images-v1:%';",
    )?;
    Ok(())
}

fn counts(p: &Profile) -> Result<(i64, i64)> {
    let db = usage_ledger::open_reader(&p.db)?;
    Ok(db.query_row(
        &format!(
            "SELECT count(*),(SELECT count(*) FROM capture_runs) FROM ({})",
            usage_ledger::TRUSTED_IMAGES
        ),
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?)
}

#[test]
fn scheduled_backfill_finishes_without_an_extra_capture() -> Result<()> {
    let p = Profile::new()?;
    history(&p, 5)?;
    fs::write(
        p.root.join("settings/settings.json"),
        json!({"codex_home":p.home,"schema_version":1,
        "timezone":"America/Toronto","capture_interval_minutes":15})
        .to_string(),
    )?;
    let server = p.start()?;
    let start = Instant::now();
    while counts(&p)?.0 < 5 {
        ensure!(
            start.elapsed() < Duration::from_secs(15),
            "idle recovery stalled: {:?}",
            counts(&p)?
        );
        thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(counts(&p)?, (5, 1));
    assert_eq!(p.total()?, 500);
    server.stop()
}

#[test]
fn manual_only_does_not_start_idle_recovery() -> Result<()> {
    let p = Profile::new()?;
    history(&p, 7)?;
    let server = p.start()?;
    assert_eq!(counts(&p)?, (3, 1));
    let manual = server.post("/v1/capture", json!({}))?;
    assert!(manual.get("image_backlog").is_none());
    assert_eq!(manual["request_kind"], "manual");
    thread::sleep(Duration::from_millis(3600));
    assert_eq!(counts(&p)?, (6, 2));
    assert_eq!(p.total()?, 700);
    server.stop()
}

#[test]
fn disabling_automatic_capture_retires_a_queued_pass() -> Result<()> {
    let p = Profile::new()?;
    history(&p, 8)?;
    let server = p.start()?;
    server.post("/v1/settings", json!({"capture_interval_minutes":15}))?;
    let manual = server.post("/v1/capture", json!({}))?;
    assert_eq!(manual["request_kind"], "manual");
    assert!(manual.get("image_backlog").is_none());
    server.post("/v1/settings", json!({"capture_interval_minutes":null}))?;
    thread::sleep(Duration::from_millis(3600));
    assert_eq!(counts(&p)?, (6, 2));
    let last = server.post("/v1/capture", json!({}))?;
    assert_eq!(last["request_kind"], "manual");
    assert_eq!(counts(&p)?, (8, 3));
    server.stop()
}
