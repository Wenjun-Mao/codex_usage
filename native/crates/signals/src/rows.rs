use crate::{
    encoding::text,
    projection::Projection,
    session::{Context, Drain, Output, Session},
};
use anyhow::{Result, ensure};
use serde_json::Value;

const PREFIX: usize = 4096;

// The tail of an exact row is never interpreted as a new top-level event.
// A partial unclassified row is retried in the next slice from its start.
pub fn parse(
    data: &[u8],
    at_end: bool,
    state: &mut Session,
    ctx: &Context,
    index: &mut i64,
    out: &mut Output,
) -> Result<usize> {
    let mut offset = 0;
    while offset < data.len() {
        let remaining = &data[offset..];
        let n = memchr::memchr(b'\n', remaining).map_or(remaining.len(), |i| i + 1);
        let row = &remaining[..n];
        let terminated = row.ends_with(b"\n");
        if state.row_drain.projection.is_some() {
            drain(state, row, terminated || at_end, out);
        } else {
            let prefix = &row[..n.min(PREFIX)];
            let mut proj = Projection::default();
            if memchr::memmem::find(prefix, b"response_item").is_some() || n > PREFIX || !terminated
            {
                proj.feed(prefix);
            }
            let outer = text(&proj.value["type"]);
            let kind = text(&proj.value["payload"]["type"]);
            let response = outer == "response_item";
            let body = response && matches!(kind, "message" | "reasoning");
            let bounded = response
                && (body
                    || (prefix.is_ascii()
                        && memchr::memmem::find(prefix, b"\\u").is_none()
                        && (matches!(
                            kind,
                            "function_call"
                                | "custom_tool_call"
                                | "function_call_output"
                                | "custom_tool_call_output"
                        ) || (kind.contains("image") && kind.contains("generation")))));
            let irrelevant = outer == "compacted"
                || (outer == "event_msg"
                    && matches!(
                        kind,
                        "agent_message"
                            | "user_message"
                            | "agent_reasoning"
                            | "exec_command_end"
                            | "agent_reasoning_raw_content"
                    ));
            if (bounded || irrelevant) && (n > PREFIX || !terminated && !at_end && n >= PREFIX) {
                if bounded {
                    state.bounded_image(ctx.home, kind, prefix, &mut out.images)
                }
                state.row_drain = Drain {
                    projection: Some(proj),
                    relevance: if bounded { "bounded" } else { "irrelevant" }.into(),
                };
                drain(state, &row[PREFIX..], terminated || at_end, out)
            } else if !terminated && !at_end {
                ensure!(offset != 0, "recovery row exceeds byte budget");
                break;
            } else if body {
                state.projected(proj, out)
            } else {
                match serde_json::from_slice::<Value>(row) {
                    Ok(obj) if obj.is_object() => {
                        if obj["type"] == "response_item"
                            && matches!(text(&obj["payload"]["type"]), "message" | "reasoning")
                        {
                            // Invalid/duplicate structural headers cannot become
                            // valid just because the generic decoder is last-wins.
                            let mut projected = Projection::default();
                            projected.feed(row);
                            state.projected(projected, out)
                        } else if !(obj["type"] == "event_msg"
                            && matches!(
                                text(&obj["payload"]["type"]),
                                "agent_message"
                                    | "user_message"
                                    | "agent_reasoning"
                                    | "exec_command_end"
                            ))
                        {
                            state.observe(&obj, ctx, index, out)
                        }
                    }
                    _ if !terminated => {
                        ensure!(offset != 0, "incomplete rollout row");
                        break;
                    }
                    _ => state.malformed(),
                }
            }
        }
        offset += n;
    }
    Ok(offset)
}

fn drain(state: &mut Session, bytes: &[u8], done: bool, out: &mut Output) {
    let Some(mut projection) = state.row_drain.projection.take() else {
        return;
    };
    if state.row_drain.relevance == "bounded" {
        projection.feed(bytes)
    }
    if done {
        if state.row_drain.relevance == "bounded" {
            state.projected(projection, out)
        }
        state.row_drain = Drain::default();
    } else {
        state.row_drain.projection = Some(projection)
    }
}
