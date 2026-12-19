use crate::{
    encoding::{iso, text, time},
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
    captured_end: bool,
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
            drain(state, row, terminated, captured_end, out);
        } else if !row.iter().all(u8::is_ascii_whitespace) {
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
            let result =
                response && matches!(kind, "function_call_output" | "custom_tool_call_output");
            if (bounded || result || irrelevant)
                && (n > PREFIX || !terminated && (body || irrelevant || n == PREFIX))
            {
                if bounded && ctx.images {
                    state.bounded_image(&ctx.home, kind, prefix, &mut out.images)
                } else if result && ctx.images && !state.image_capture.is_empty() {
                    // Unicode and escaped headers cannot use the image
                    // prefix heuristic. Retry a clipped result from its
                    // start when it can still fit in a fresh slice.
                    if !terminated && !captured_end && offset != 0 {
                        break;
                    }
                    if (terminated || captured_end)
                        && let Ok(full) = serde_json::from_slice::<Value>(row)
                        && full["type"] == "response_item"
                        && full["payload"]["type"] == kind
                    {
                        let at = time(&full["timestamp"]).map(iso).unwrap_or_default();
                        state.image(&ctx.home, &full, &at, &mut out.images);
                    }
                }
                state.row_drain = Drain {
                    projection: Some(proj),
                    relevance: if irrelevant { "irrelevant" } else { "bounded" }.into(),
                };
                drain(state, &row[prefix.len()..], terminated, captured_end, out)
            } else if !terminated && !captured_end {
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

// A captured extent can stop mid-string even at physical EOF. Without
// a delimiter, only a structurally complete projection can be committed.
fn drain(
    state: &mut Session,
    bytes: &[u8],
    terminated: bool,
    captured_end: bool,
    out: &mut Output,
) {
    let Some(mut projection) = state.row_drain.projection.take() else {
        return;
    };
    if state.row_drain.relevance == "bounded" {
        projection.feed(bytes)
    }
    if terminated || captured_end && projection.complete() {
        if state.row_drain.relevance == "bounded" {
            state.projected(projection, out)
        }
        state.row_drain = Drain::default();
    } else {
        state.row_drain.projection = Some(projection)
    }
}
