use crate::{
    alignment::{self, Mode},
    images, inventory,
    session::Context,
    settle,
    source::{Cursor, Parsed, Source, Stats},
};
use anyhow::{Context as _, Result};
use rusqlite::{Connection, OptionalExtension, params};
use std::{io, path::Path};

pub(crate) fn context(db: &Connection, home: &Path, s: &Source) -> Result<Context> {
    let first = db
        .prepare_cached(
            "SELECT timestamp,input_tokens,cached_input_tokens,cache_write_input_tokens,
        output_tokens,reasoning_output_tokens,total_tokens FROM ledger_usage_events
        WHERE generation_id=? AND source_record_index=0",
        )?
        .query_row([s.generation], |r| {
            Ok((
                r.get(0)?,
                [
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ],
            ))
        })
        .optional()?;
    Ok(Context {
        home: home.to_owned(),
        images: true,
        stem: s
            .path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_owned(),
        opening: crate::opening::load(db, s)?,
        first,
    })
}

pub fn read(
    db: &Connection,
    home: &Path,
    s: &Source,
    cp: Option<&Cursor>,
    stats: &mut Stats,
    budget: u64,
) -> Result<Result<Parsed>> {
    let ctx = context(db, home, s)?;
    // Database errors roll back the publication. A bad source has a terminal
    // coverage reason and must not starve other sources in the queue.
    Ok(s.read(&ctx, cp, stats, budget))
}

fn failure(err: &anyhow::Error) -> &'static str {
    if err
        .downcast_ref::<io::Error>()
        .is_some_and(|e| e.kind() == io::ErrorKind::NotFound)
    {
        "missing_source"
    } else {
        "unverifiable_or_oversize_source"
    }
}

pub fn slice(db: &Connection, home: &Path, stats: &mut Stats, budget: u64) -> Result<bool> {
    let mut work = inventory::schedule(db)?;
    alignment::queue(db, &mut work)?;
    if work.discovered {
        settle::touch(db)?;
        stats.changed = true
    }
    let mut remaining = budget;
    let initial_bytes = stats.source_bytes;
    let mut image_changed = false;
    let jobs = inventory::pending(db)?;
    let mut served = db.query_row(
        "SELECT coalesce(max(served),0) FROM speed_recovery",
        [],
        |r| r.get::<_, i64>(0),
    )?;
    let mut touched = false;
    let mut accepted = false;
    let mut ids = settle::Ids::new();
    for (i, job) in jobs.iter().enumerate() {
        let s = &job.source;
        let (mut mode, raw) = alignment::checkpoint(db, job)?;
        let cp = if raw.is_empty() {
            Ok(None)
        } else {
            serde_json::from_str::<Cursor>(&raw).map(Some)
        };
        let start = cp
            .as_ref()
            .ok()
            .and_then(|c| c.as_ref())
            .map_or(0, |c| c.byte_offset);
        let bytes = if mode == Mode::Rebuild {
            budget
        } else {
            s.size.saturating_sub(start)
        };
        // Fresh native captures lack inline parser signals. Batch only those
        // small files that fit the remainder, never a second history slice.
        let guards = 6 * s.size.min(64 * 1024) + 2 * start.min(64 * 1024);
        if i != 0
            && (mode != Mode::Ordinary
                || !job.native
                || bytes > remaining
                || stats.source_bytes - initial_bytes + bytes + guards > budget + 640 * 1024)
        {
            break;
        }
        let limit = remaining;
        remaining = remaining.saturating_sub(bytes);
        stats.sources += 1;
        let parsed = match cp.map_err(anyhow::Error::from).and_then(|cp| {
            alignment::verify(s, cp.as_ref(), mode)?;
            Ok(cp)
        }) {
            Ok(Some(cp)) if mode == Mode::Rebuild => {
                let mut ctx = context(db, home, s)?;
                ctx.images = false;
                let previous = alignment::preceding(db, s, &cp)?;
                s.interrupted(&ctx, &cp, previous.as_deref(), stats, limit)
                    .map(|(parsed, interrupted)| {
                        if !interrupted {
                            mode = Mode::Replay;
                        }
                        parsed
                    })
            }
            Ok(cp) => {
                let parsed = read(db, home, s, cp.as_ref(), stats, limit)?;
                if mode == Mode::Replay
                    && let Ok(p) = &parsed
                    && (p.cursor.next_record_index > s.records
                        || p.cursor.byte_offset == s.size
                            && p.cursor.next_record_index != s.records
                        || !settle::aligned(
                            db,
                            s.generation,
                            cp.context("missing signal checkpoint")?.next_record_index,
                            &p.output.speed,
                        )?)
                {
                    Err(anyhow::anyhow!("signal replay disagreement"))
                } else {
                    parsed
                }
            }
            Err(e) => Err(e),
        };
        let mut checkpoint = String::new();
        let (status, reason) = match parsed {
            Ok(mut parsed) => {
                if inventory::source(db, s.generation)?.as_ref() != Some(s)
                    || s.recheck(home, &parsed, stats).is_err()
                {
                    break;
                }
                let cursor = &mut parsed.cursor;
                if mode != Mode::Ordinary && cursor.byte_offset < s.size {
                    alignment::seal(s, cursor)?;
                    inventory::put(
                        db,
                        &inventory::cursor_key(s.generation),
                        &serde_json::to_string(cursor)?,
                    )?;
                }
                if mode == Mode::Rebuild {
                    alignment::retract(db, s, cursor, &mut ids)?;
                    accepted = true;
                }
                settle::cache(db, &s.key, &parsed.output.speed)?;
                accepted |= settle::publish(db, &s.key, s.generation, &mut ids)?;
                // Timing may be several slices behind the language writer.
                // Its partial image state cannot supersede a settled call.
                if mode == Mode::Ordinary && !job.legacy && !images::coverage::installed(db, s)? {
                    image_changed |=
                        images::store::recover(db, &s.key, s.generation, &parsed.output.images)?;
                    if cursor.byte_offset == s.size && cursor.next_record_index == s.records {
                        image_changed |= images::coverage::finish(db, s)?;
                    }
                }
                if cursor.byte_offset < s.size {
                    checkpoint = serde_json::to_string(cursor)?;
                    ("pending", "")
                } else if cursor.next_record_index != s.records {
                    ("unmeasurable", "unverifiable_or_oversize_source")
                } else {
                    inventory::put(
                        db,
                        &inventory::cursor_key(s.generation),
                        &serde_json::to_string(cursor)?,
                    )?;
                    settle::status(db, s.generation)?
                }
            }
            Err(e) => {
                // Do not spend every idle recovery slot on the same corrupt
                // proof. A corrected anchor or a new capture reopens it.
                if mode == Mode::Rebuild {
                    checkpoint = raw;
                }
                ("unmeasurable", failure(&e))
            }
        };
        served = served
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("speed recovery order overflow"))?;
        db.prepare_cached("UPDATE speed_recovery SET status=?,reason=?,checkpoint_json=?,served=? WHERE generation_id=?")?
            .execute(params![status,reason,checkpoint,served,s.generation])?;
        if let Some((old, why)) = work.prior.remove(&s.generation) {
            touched |= status != old || reason != why;
        } else if !job.native || !work.discovered || status == "pending" {
            touched = true;
        }
        if mode != Mode::Ordinary || !job.native || remaining == 0 {
            break;
        }
    }
    settle::resolve(db, ids)?;
    touched |= !work.prior.is_empty();
    stats.changed |= accepted || touched;
    if accepted {
        settle::touch(db)?
    }
    if touched && (!accepted || !jobs.first().is_some_and(|j| j.native)) {
        settle::touch(db)?
    }
    Ok(image_changed)
}
