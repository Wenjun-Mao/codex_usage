//! Match a replay against retained usage, in source order and bounded space.
use super::{INVALID, STALE};
use crate::parser::Record;
use anyhow::{Context, Result, ensure};
use rusqlite::Connection;

enum Match {
    MissingOpening,
    ExactPrefix,
}

pub(crate) fn verify_restoration(
    db: &Connection,
    key: &str,
    replay: impl Iterator<Item = Result<Record>>,
) -> Result<usize> {
    compare(db, key, replay, Match::MissingOpening)
}

// A cache repair cannot change a single event or relabel a retained project.
pub(crate) fn verify_exact_prefix(
    db: &Connection,
    key: &str,
    replay: impl Iterator<Item = Result<Record>>,
) -> Result<()> {
    compare(db, key, replay, Match::ExactPrefix).map(|_| ())
}

fn compare(
    db: &Connection,
    key: &str,
    mut replay: impl Iterator<Item = Result<Record>>,
    mode: Match,
) -> Result<usize> {
    let mut q = db.prepare(
        "select timestamp, timestamp_us, session_id, turn_id, model, effort, collaboration_mode,
         project_key, project_aliases_json, cwd, git_repository_url, git_branch, parent_thread_id,
         usage_role,
         input_tokens, cached_input_tokens, cache_write_input_tokens, output_tokens,
         reasoning_output_tokens, total_tokens, project_label
         from usage_records where file_key=? order by record_index",
    )?;
    let mut rows = q.query([key])?;
    // An exact opening adds at most one initial delta. Keep both alignments
    // alive until disambiguated (different events can be visually identical).
    let mut offsets = match mode {
        Match::MissingOpening => vec![0, 1],
        Match::ExactPrefix => vec![0],
    };
    let mut pair = [replay.next().transpose()?, replay.next().transpose()?];
    while let Some(row) = rows.next()? {
        let mut tokens = [0; 6];
        for (i, n) in tokens.iter_mut().enumerate() {
            *n = row.get(14 + i)?;
        }
        let t = |i| row.get::<_, String>(i);
        let aliases: Vec<String> = serde_json::from_str(&t(8)?).context(INVALID)?;
        let mut possible = Vec::new();
        for shift in offsets {
            let Some(r) = &pair[shift] else {
                continue;
            };
            if r.usage.array() == tokens
                && crate::state::iso(r.time) == t(0)?
                && r.time.timestamp_micros() == row.get::<_, i64>(1)?
                && r.task == t(2)?
                && r.turn == t(3)?
                && r.model == t(4)?
                && r.effort == t(5)?
                && r.mode == t(6)?
                && r.project.key == t(7)?
                && (matches!(mode, Match::MissingOpening) || r.project.label == t(20)?)
                && r.project.aliases == aliases
                && r.project.cwd == t(9)?
                && r.project.repository == t(10)?
                && r.project.branch == t(11)?
                && r.parent == t(12)?
                && r.role == t(13)?
            {
                possible.push(shift);
            }
        }
        ensure!(!possible.is_empty(), STALE);
        offsets = possible;
        pair[0] = pair[1].take();
        pair[1] = replay.next().transpose()?;
    }
    if matches!(mode, Match::ExactPrefix) {
        ensure!(pair[0].is_none(), STALE);
    }
    Ok(offsets[0])
}
