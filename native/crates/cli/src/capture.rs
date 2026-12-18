//! A session CLI request is synchronous. Finish resumable parser batches
//! before querying; do not mistake an incomplete record for resumable work.
use crate::Request;
use anyhow::{Context, Result, bail, ensure};
use rusqlite::Connection;
use serde_json::{Value, json};

pub fn refresh(writer: &mut Connection, request: &Request) -> Result<Value> {
    let mut previous = None;
    let mut stalled = 0;
    let mut work = json!({});
    for _ in 0..4096 {
        let mut stats = usage_ingest::capture_scoped(
            writer,
            &request.fixture.home,
            &request.fixture.scratch,
            request.selection.transitions,
            Default::default(),
            &[],
        )?;
        for name in [
            "files_parsed",
            "files_full_parsed",
            "files_appended",
            "append_fallbacks",
            "source_bytes_read",
            "files_removed",
        ] {
            let count = stats[name].as_u64().context("missing capture counter")?;
            let total = work[name]
                .as_u64()
                .unwrap_or_default()
                .checked_add(count)
                .context("capture counter overflow")?;
            work[name] = json!(total);
            stats[name] = json!(total);
        }
        if stats["resumable_files"] == 0 && stats["deferred_files"] == 0 {
            return Ok(stats);
        }

        let state = (
            stats["pending_bytes"].as_i64(),
            stats["deferred_files"].as_u64(),
            stats["resumable_files"].as_u64(),
        );
        if Some(state) == previous && stats["staged_files"] == 0 {
            stalled += 1;
            ensure!(
                stalled < 8,
                "usage capture stalled; refusing a partial export"
            );
        } else {
            stalled = 0;
        }
        previous = Some(state);
    }
    bail!("usage capture batch limit reached; retry to resume")
}
