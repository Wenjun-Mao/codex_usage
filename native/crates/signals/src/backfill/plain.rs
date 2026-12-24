use super::Step;
use crate::{
    recovery,
    source::{Cursor, SLICE, Source, Stats},
};
use anyhow::{Result, ensure};
use rusqlite::Connection;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::Path;

// A legacy cursor can have valid byte guards but belong to a different
// generation. Bind the complete pending state too, not just the offset.
fn seal(identity: &str, cursor: &Cursor) -> Result<String> {
    let mut hash = Sha256::new_with_prefix(identity);
    hash.update(serde_json::to_vec(cursor)?);
    Ok(hex::encode(hash.finalize()))
}

fn resume(value: &Value, identity: &str, task: &str, s: &Source) -> Option<Cursor> {
    let cursor: Cursor = serde_json::from_value(value.clone()).ok()?;
    (cursor.session_id == task
        && cursor.source_device == s.device
        && cursor.source_inode == s.inode
        && cursor.byte_offset > 0
        && cursor.byte_offset <= s.size
        && (0..=s.records).contains(&cursor.next_record_index)
        && value["owner_seal"] == seal(identity, &cursor).ok()?)
    .then_some(cursor)
}

pub(super) fn read(
    db: &Connection,
    home: &Path,
    trusted: &Source,
    path: &Path,
    task: &str,
    identity: &str,
    checkpoint: Option<&Value>,
) -> Result<Step> {
    // A rename may precede ingest's inventory update. The original device,
    // inode and both byte windows still have to match on two fresh handles.
    let mut source = trusted.clone();
    source.path = path.into();
    source.missing = false;
    let prior = checkpoint.and_then(|v| resume(v, identity, task, &source));
    let mut stats = Stats::default();
    let parsed = recovery::read(db, home, &source, prior.as_ref(), &mut stats, SLICE)??;
    ensure!(
        parsed.cursor.session_id == task
            && parsed.output.images.values().all(|op| op.task_id == task),
        "image owner changed"
    );
    source.recheck(home, &parsed, &mut stats)?;
    let position = parsed.cursor.byte_offset;
    if position == source.size && path.metadata()?.len() == source.size {
        return Ok(Step::Complete(parsed.output.images));
    }
    if position == source.size && prior.is_some_and(|cp| cp.byte_offset == position) {
        // The physical file is ahead of the last trusted publication.
        return Ok(Step::Wait);
    }
    let mut value = serde_json::to_value(&parsed.cursor)?;
    value["owner_seal"] = json!(seal(identity, &parsed.cursor)?);
    Ok(Step::Slice(parsed.output.images, value))
}
