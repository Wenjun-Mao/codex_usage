//! Per-thread work observations for the synthetic qualification binary only.
use std::cell::Cell;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Work {
    pub history_loads: u64,
    pub price_scans: u64,
    pub pace_fits: u64,
}

thread_local!(static COUNTS: Cell<Work> = Cell::default());

pub(crate) fn record(update: impl FnOnce(&mut Work)) {
    let mut next = COUNTS.get();
    update(&mut next);
    COUNTS.set(next);
}

pub fn take() -> Work {
    COUNTS.take()
}
