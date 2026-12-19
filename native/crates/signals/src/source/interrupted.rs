//! Recover a v3.1.0 cursor which committed a partial output as a complete
//! observation. The only retained copy of the opening counter can be here.
use super::{Cursor, Parsed, Source, Stats, read_at, stamp};
use crate::{
    encoding::{iso, millis, text, time},
    rows,
    session::{Context, Output, Session},
    timing::{KEYS, Timing, counts},
};
use anyhow::{Context as _, Result, ensure};
use serde_json::Value;

impl Source {
    pub fn interrupted(
        &self,
        ctx: &Context,
        cp: &Cursor,
        previous: Option<&str>,
        stats: &mut Stats,
        limit: u64,
    ) -> Result<(Parsed, bool)> {
        ensure!(!self.missing, "missing signal source");
        let mut file = self.open(&ctx.home, stats)?;
        let opened = self.verify(&mut file, stats)?;
        let mut session = self.resume(&mut file, cp, stats)?;
        ctx.opening.check(&session)?;
        // A genuinely malformed, terminated output can carry the same
        // diagnostic. Keep its original reason and don't retract anything.
        ensure!(cp.byte_offset > 0, "empty interrupted prefix");
        let interrupted = read_at(&mut file, cp.byte_offset - 1, 1, stats)? != b"\n";
        let mut cursor = cp.clone();
        if interrupted {
            let start = cp.byte_offset.saturating_sub(limit);
            let bytes = read_at(&mut file, start, cp.byte_offset - start, stats)?;
            ensure!(
                cp.next_record_index == 0 || previous.is_some(),
                "missing preceding event"
            );
            let raw: Value = serde_json::from_str(&cp.state_json)?;
            restore(
                &bytes,
                start,
                &mut session,
                ctx,
                previous,
                &raw["speed_state"],
            )?;
            cursor.state_json = serde_json::to_string(&session)?;
        }
        ensure!(
            stamp(&file)? == opened,
            "signal source changed during repair"
        );
        Ok((
            Parsed {
                cursor,
                output: Output::default(),
                opened,
            },
            interrupted,
        ))
    }
}

fn after_counter(
    bytes: &[u8],
    start: u64,
    saved: &Session,
    trusted: &str,
    replay: &mut Session,
) -> Result<usize> {
    // Never interpret the first fragment of a clipped lookback as a row.
    let mut lines = bytes.split_inclusive(|b| *b == b'\n');
    if start != 0 {
        lines.next();
    }
    let fragment = lines.next_back().context("missing interrupted row")?;
    let mut offset = bytes.len() - fragment.len();
    replay.current_model.clone_from(&saved.current_model);
    replay.current_turn_id.clone_from(&saved.current_turn_id);
    let mut found = false;
    let counter = saved.previous_usage.as_ref().context("missing counter")?;
    ensure!(
        KEYS.iter().all(|k| counter.get(k).is_some()),
        "partial counter"
    );
    let previous = counts(counter).context("invalid counter")?;
    for line in lines.rev() {
        if memchr::memmem::find(line, b"token_count").is_some()
            && let Ok(obj) = serde_json::from_slice::<Value>(line)
            && obj["type"] == "event_msg"
            && obj["payload"]["type"] == "token_count"
            && !obj["payload"]["info"]["total_token_usage"].is_null()
        {
            let raw = &obj["payload"]["info"]["total_token_usage"];
            ensure!(counts(raw) == Some(previous), "interrupted counter changed");
            if !found {
                ensure!(
                    saved
                        .history_gap_ordinal
                        .is_none_or(|n| obj["ordinal"].as_u64() == Some(n)),
                    "interrupted ordinal changed"
                );
                replay.speed_state = Timing::boundary(
                    &saved.current_turn_id,
                    &saved.current_model,
                    millis(&obj["timestamp"]),
                );
                found = true;
            }
            // A later zero-delta snapshot can repeat the same counter.
            if time(&obj["timestamp"]).map(iso).as_deref() == Some(trusted) {
                return Ok(offset);
            }
        }
        if !found {
            offset -= line.len();
        }
    }
    anyhow::bail!("counter outside signal repair budget")
}

fn restore(
    bytes: &[u8],
    start: u64,
    saved: &mut Session,
    ctx: &Context,
    trusted: Option<&str>,
    original: &Value,
) -> Result<()> {
    ensure!(
        saved.history_gap_ordinal.is_some() == ctx.opening.gap()
            && saved.row_drain.projection.is_none()
            && saved.row_drain.relevance.is_empty(),
        "not an interrupted signal cursor"
    );
    let mut replay = Session::initial(&ctx.stem);
    let offset = if let Some(trusted) = trusted {
        after_counter(bytes, start, saved, trusted, &mut replay)?
    } else {
        // A zero-index claim has no preceding trusted event. Verify it
        // against the entire prefix only if that fits this same budget.
        ensure!(start == 0, "unproven zero-index cursor");
        0
    };
    // Rebuild the timing state since the counter, including any intervening
    // items. The original tool observation overwrote last_at and reason;
    // clearing the reason alone could resurrect genuinely unsafe timing.
    let mut output = Output::default();
    let mut index = 0;
    let suffix = &bytes[offset..];
    let used = rows::parse(suffix, false, &mut replay, ctx, &mut index, &mut output)?;
    let projection = replay
        .row_drain
        .projection
        .as_ref()
        .context("missing projection")?;
    ensure!(
        used == suffix.len()
            && index == 0
            && output.speed.facts.is_empty()
            && (trusted.is_some()
                || replay.task() == saved.task()
                    && replay.previous_usage == saved.previous_usage
                    && replay.history_gap_ordinal == saved.history_gap_ordinal)
            && replay.current_model == saved.current_model
            && replay.current_turn_id == saved.current_turn_id
            && replay.row_drain.relevance == "bounded"
            && projection.interrupted()
            && projection.value["type"] == "response_item"
            && matches!(
                text(&projection.value["payload"]["type"]),
                "custom_tool_call_output" | "function_call_output" | "message" | "reasoning"
            ),
        "unverified interrupted observation"
    );
    let mut before = replay.speed_state.clone();
    before.observe(
        &projection.value,
        &saved.current_model,
        &saved.current_turn_id,
        &mut output.speed,
    );
    before.dirty("incomplete_output_projection");
    ensure!(
        serde_json::to_value(before)? == *original,
        "interrupted timing state changed"
    );
    saved.row_drain = replay.row_drain;
    saved.speed_state = replay.speed_state;
    Ok(())
}
