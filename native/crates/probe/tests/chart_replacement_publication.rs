//! Writer half of the dashboard's selected-range readings regression.
use anyhow::Result;
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};
use usage_probe::Probe;

const RESET: i64 = 1_791_892_800;

fn replies(home: &Path, plan: &str, used: usize, duration: Option<i64>) -> Result<PathBuf> {
    let mut primary = json!({"usedPercent": used, "resetsAt": RESET});
    if let Some(minutes) = duration {
        primary["windowDurationMins"] = json!(minutes);
    }
    let account = if plan.is_empty() {
        json!({})
    } else {
        json!({"planType": plan})
    };
    let frames = [
        json!({"id":1, "result":{}}),
        json!({"id":2, "result":{"account": account}}),
        json!({"id":3, "result":{"rateLimits":{"primary": primary}}}),
        json!({"id":4, "result":{"summary":{"lifetimeTokens": 100}}}),
    ];

    // Queue the four small replies in protocol order, then keep stdin open
    // until the probe finishes. No discovery or ambient executable override.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let exe = home.join(format!("fixture-{used}"));
        let mut script = String::from("#!/bin/sh\n");
        for frame in frames {
            script.push_str(&format!("printf '%s\\n' '{frame}'\n"));
        }
        script.push_str("while IFS= read -r request; do :; done\n");
        fs::write(&exe, script)?;
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o700))?;
        Ok(exe)
    }
    #[cfg(windows)]
    {
        let exe = home.join(format!("fixture-{used}.cmd"));
        let mut script = String::from("@echo off\r\n");
        for frame in frames {
            script.push_str(&format!("echo {frame}\r\n"));
        }
        script.push_str(":drain\r\nset /p request=\r\nif not errorlevel 1 goto drain\r\n");
        fs::write(&exe, script)?;
        Ok(exe)
    }
}

#[test]
fn published_chart_readings_retain_missing_plan_duration_and_live_source() -> Result<()> {
    for durations in [&[None, Some(10080)][..], &[None, Some(300)], &[Some(300)]] {
        let home = tempfile::tempdir()?;
        let path = home.path().join("private/ledger");
        let mut db = usage_ledger::open_writer(&path)?;
        let prior = usage_ledger::revision(&db)?;
        for (i, &duration) in durations.iter().enumerate() {
            let plan = if duration.is_none() { "" } else { "pro" };
            let exe = replies(home.path(), plan, 30 + i, duration)?;
            Probe::run(home.path(), Some(&exe)).publish(&mut db, 41 + i as i64)?;
        }
        drop(db);

        let db = usage_ledger::open_reader(&path)?;
        assert_eq!(usage_ledger::revision(&db)?, prior + durations.len() as i64);
        let mut stmt = db.prepare(
            "select r.capture_run_id, r.plan, o.plan, o.duration_minutes, o.used_percent,
                    o.resets_at, p.provenance, o.limit_id, o.slot, r.timestamp=o.timestamp
             from quota_reads r join quota_provenance p on p.source_key='read:'||r.read_id
             join quota_observations o using(observation_key) order by r.read_id",
        )?;
        let mut rows = stmt.query([])?;
        for (i, duration) in durations.iter().enumerate() {
            let r = rows.next()?.expect("published chart reading");
            let plan = if duration.is_none() { "" } else { "pro" };
            assert_eq!(r.get::<_, i64>(0)?, 41 + i as i64);
            assert_eq!(r.get_ref(1)?.as_str()?, plan);
            assert_eq!(r.get_ref(2)?.as_str()?, plan);
            assert_eq!(r.get::<_, Option<i64>>(3)?, *duration);
            assert_eq!(r.get::<_, f64>(4)?, (30 + i) as f64);
            assert_eq!(r.get::<_, i64>(5)?, RESET);
            assert_eq!(r.get_ref(6)?.as_str()?, "live");
            assert_eq!(r.get_ref(7)?.as_str()?, "codex");
            assert_eq!(r.get_ref(8)?.as_str()?, "primary");
            assert!(r.get::<_, bool>(9)?);
        }
        assert!(rows.next()?.is_none());
    }
    Ok(())
}
