use crate::{
    counters::{CONFLICT, Usage},
    history::History,
    inventory::{Guards, Source},
    project::Project,
    reader::{Reader, Row},
    state::{Metadata, State, timestamp},
    transitions::Candidate,
};
use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Record {
    pub time: DateTime<Utc>,
    pub usage: Usage,
    pub task: String,
    pub parent: String,
    pub role: String,
    pub turn: String,
    pub model: String,
    pub effort: String,
    pub mode: String,
    pub project: Project,
}

pub struct Parsed {
    pub conflict: bool,
    pub more: bool,
    pub images: usage_signals::ImageBatch,
    pub audio: crate::audio::Batch,
    pub quota: usage_probe::QuotaCache,
    pub state: State,
    pub records: Vec<Record>,
    pub candidates: Vec<Candidate>,
    pub guards: Guards,
}

pub fn model(p: &Value) -> &str {
    nonempty(&p["model"])
        .or_else(|| nonempty(&p["collaboration_mode"]["settings"]["model"]))
        .unwrap_or("")
}
fn nonempty(v: &Value) -> Option<&str> {
    v.as_str().filter(|s| !s.is_empty())
}
fn update(target: &mut String, s: &str) {
    if !s.is_empty() {
        s.clone_into(target)
    }
}

#[derive(Clone, Copy)]
pub enum Mode {
    Initial,
    Append,
    Replay { rebound: bool },
}

pub fn parse(
    s: &Source,
    history: &mut History<'_>,
    mut state: State,
    start: u64,
    mode: Mode,
) -> Result<Parsed> {
    let mut reader = match &history.projection {
        Some(p) => Reader::bounded(s, p.input.duplicate()?, start, history.quantum)?,
        None => Reader::new(s, start, history.quantum)?,
    };
    reader.keep_skipped = history.projection.is_some();
    let mut offset = start;
    let mut records = Vec::new();
    let home = s.dir.parent().context("missing sessions parent")?;
    let mut images = match mode {
        Mode::Replay { .. } => usage_signals::ImageBatch::for_replay(&state.image_capture)?,
        _ => usage_signals::ImageBatch::new(&state.image_capture)?,
    };
    let mut audio = crate::audio::Batch::default();
    let mut quota = usage_probe::QuotaCache::default();
    let mut candidates = Vec::new();
    let mut project = None;
    let mut drain = state.row_drain.as_object().is_some_and(|v| !v.is_empty());
    if drain && state.row_drain["relevance"] == "rebound_compaction" {
        ensure!(state.rebound_ordinal.is_some(), CONFLICT);
        reader.compaction = Some(serde_json::from_value(state.row_drain["body"].clone())?);
        drain = false;
    } else if drain {
        ensure!(
            matches!(
                state.row_drain["relevance"].as_str(),
                Some("irrelevant" | "bounded")
            ),
            "unknown row drain"
        )
    }
    let mut conflict = false;
    while reader.position < reader.end() {
        let rebound = state.rebound_ordinal;
        let before = history.bytes;
        let row = reader.next(&mut history.bytes, drain, rebound.is_some());
        history.primary += history.bytes - before;
        let row = row?;
        if !matches!(row, Row::Pending)
            && let Some(p) = &mut history.projection
        {
            p.timing.observe(reader.bytes())?;
        }
        if !drain && reader.compaction.is_none() && matches!(&row, Row::Skip | Row::Drain) {
            images.prefix(home, reader.prefix(), &state)?;
        }
        match row {
            Row::Pending => break,
            Row::Compacted(ordinal) => {
                state.rebound_ordinal = Some(rebound.context(CONFLICT)?.max(ordinal));
                state.row_drain = json!({});
            }
            Row::Drain if reader.compaction.is_some() => {
                state.row_drain =
                    json!({"relevance":"rebound_compaction","body":reader.compaction});
            }
            Row::Drain => {
                state.row_drain = json!({"relevance":"irrelevant","projection":{
                    "stack":[],"value":{},"token":null,"done":false,"error":true,"utf8":""}});
            }
            Row::Skip => {
                drain = false;
                state.row_drain = json!({});
            }
            Row::Malformed => {
                ensure!(history.archive.is_none(), "unreadable archive record");
                if rebound.is_some() {
                    if records.is_empty() {
                        bail!(CONFLICT)
                    }
                    conflict = true;
                    break;
                }
                if state.history_gap_ordinal.is_some() {
                    state.previous_usage = None;
                }
            }
            Row::Json(row) => {
                let stamp = timestamp(&row["timestamp"]);
                let prior = state.previous_usage.is_some();
                let delta = if let Some(last) = rebound {
                    match state.recovered(&row, stamp.is_some(), last) {
                        Ok(None) => {
                            offset = reader.position;
                            continue;
                        }
                        Ok(Some(delta)) => delta,
                        Err(e) if records.is_empty() => return Err(e),
                        Err(_) => {
                            conflict = true;
                            break;
                        }
                    }
                } else {
                    None
                };
                images.observe(home, &row, reader.bytes(), &state)?;
                audio.observe(&mut state, &row, reader.bytes(), &s.project_root);
                quota.observe(&row);
                let p = &row["payload"];
                match row["type"].as_str() {
                    Some("session_meta") => {
                        ensure!(
                            history.archive.is_none() || state.root_metadata.is_none(),
                            "archive owner changed"
                        );
                        state.metadata = Metadata::parse(&row, s)?;
                        project = None;
                        if state.root_metadata.is_none() {
                            let (_, inline) = state.metadata.identity(s.id.as_ref())?;
                            state.root_session_id = state.metadata.session_id.clone();
                            state.root_session_is_fork = !state.metadata.forked_from_id.is_empty();
                            state.root_inline_replay_possible = inline;
                            state.subagent_own_activity_started = !(state.metadata.is_subagent
                                && state.root_session_is_fork
                                && inline);
                            state.root_metadata = Some(state.metadata.clone());
                            history.seed(&mut state, s, matches!(mode, Mode::Initial))?;
                            if matches!(mode, Mode::Replay { rebound: true })
                                && state.history_baseline_pending
                            {
                                state.history_baseline_pending = false;
                                state.rebound_ordinal = state.metadata.history_ordinal;
                            }
                        }
                    }
                    Some("inter_agent_communication_metadata") => {
                        state.subagent_own_activity_started = true
                    }
                    Some("turn_context") => {
                        let collab = &p["collaboration_mode"];
                        update(&mut state.current_model, model(p));
                        update(
                            &mut state.current_turn_id,
                            nonempty(&p["turn_id"]).unwrap_or(""),
                        );
                        update(
                            &mut state.current_effort,
                            nonempty(&p["effort"])
                                .or_else(|| nonempty(&collab["settings"]["reasoning_effort"]))
                                .unwrap_or(""),
                        );
                        update(
                            &mut state.current_mode,
                            nonempty(&collab["mode"]).unwrap_or(""),
                        );
                    }
                    Some("response_item") if p["type"] == "function_call" => {
                        if let Some(time) = stamp {
                            candidates.extend(Candidate::from_arguments(
                                &p["arguments"],
                                time,
                                &state.metadata.session_id,
                            ));
                        }
                    }
                    Some("event_msg") if p["type"] == "task_started" => {
                        update(
                            &mut state.current_turn_id,
                            nonempty(&p["turn_id"]).unwrap_or(""),
                        );
                        update(
                            &mut state.current_mode,
                            nonempty(&p["collaboration_mode_kind"]).unwrap_or(""),
                        );
                    }
                    Some("event_msg") if p["type"] == "token_count" => {
                        let raw = &p["info"]["total_token_usage"];
                        if let Some(p) = &mut history.projection {
                            crate::archive::verify_counter(p, &state, &row, stamp.is_some())?;
                        }
                        let delta = if rebound.is_some() || raw.is_null() {
                            delta
                        } else {
                            state.counter(raw, row["ordinal"].as_u64(), stamp.is_some())?
                        };
                        if let (Some(usage), Some(time)) =
                            (delta, stamp.or(state.metadata.timestamp))
                            && !replay(&state, prior)
                        {
                            let m = &state.metadata;
                            let project = project.get_or_insert_with(|| {
                                Project::from_metadata(m, Some(&s.project_root))
                            });
                            if let Some(p) = &mut history.projection {
                                p.reserve_record(&state, project)?;
                            }
                            records.push(Record {
                                time,
                                usage,
                                project: project.clone(),
                                task: m.session_id.clone(),
                                parent: m.parent_thread_id.clone(),
                                role: if m.is_subagent { "subagent" } else { "root" }.into(),
                                model: state.current_model.clone(),
                                turn: state.current_turn_id.clone(),
                                effort: state.current_effort.clone(),
                                mode: state.current_mode.clone(),
                            });
                            if state.root_session_is_fork && m.session_id == state.root_session_id {
                                state.counted_root_fork_usage = true;
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        offset = reader.position;
    }
    if history.projection.is_none() {
        reader.check(s)?;
    }
    // A rejected complete row is blocked on corrected evidence. Only
    // exhausting our own slice makes the suffix automatically resumable.
    let more = !conflict && reader.end() < s.stamp.size && reader.position == reader.end();
    if more && offset == start {
        bail!(if history.quantum == history.full_quantum {
            crate::schedule::OVERSIZE
        } else {
            crate::schedule::DEFER
        })
    }
    let guards = match &mut history.projection {
        Some(p) => p.input.windows(offset, &mut history.bytes)?,
        None => s.windows(offset, &mut history.bytes)?,
    }
    .guards(offset);
    state.image_capture = images.pending()?;
    Ok(Parsed {
        images,
        audio,
        conflict,
        more,
        quota,
        state,
        records,
        candidates,
        guards,
    })
}

fn replay(state: &State, had_previous: bool) -> bool {
    state.root_session_is_fork
        && state.root_inline_replay_possible
        && ((state.root().is_subagent && !state.subagent_own_activity_started)
            || state.metadata.session_id != state.root_session_id
            || (!state.counted_root_fork_usage && !had_previous))
}
