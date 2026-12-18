//! A diagnostic can request fresh proof, never authorize an append.
use super::{DEPENDENCY, INVALID, REPLICA, SHORT, STALE, Saved, schedule};
use anyhow::Error;

const UNAVAILABLE: &str = "source unavailable or malformed during capture";
const SUFFIX: &str = "stale append checkpoint: unreadable or malformed suffix";

pub(super) fn allowed(saved: &Saved, staging: bool) -> bool {
    let error = saved.error.as_str();
    // Keep a structural failure sticky even if a later scan sees a short
    // source or a different replica. A staged replay has its own proofs.
    if error == INVALID {
        return false;
    }
    staging
        || crate::handoff::retry_replica(saved)
        || matches!(
            error,
            "" | STALE
            | crate::counters::CONFLICT
            | REPLICA
            | SHORT
            | "paginated_history_shorter_than_retained_prefix"
            | DEPENDENCY
            | crate::stage::PROGRESS
            | schedule::OVERSIZE
            | SUFFIX
            // Older writers coalesced row failures with source read errors.
            | UNAVAILABLE
            | "paginated_history_counter_precedes_baseline"
            | "paginated_history_invalid_ordinal"
            | "paginated_history_invalid_reference"
            | "paginated_history_json_projection_limit"
        )
}

pub(super) fn parse_error(e: Error, append: bool) -> Error {
    if append && !e.is::<rusqlite::Error>() && reason(&e) == UNAVAILABLE {
        e.context(SUFFIX)
    } else {
        e
    }
}

pub fn reason(e: &Error) -> String {
    let msg = e.to_string();
    if msg.starts_with("paginated_") || msg.starts_with("stale append checkpoint:") {
        msg
    } else {
        UNAVAILABLE.into()
    }
}
