//! Ledger-only metrics. The caller pins the same read snapshot as language usage.
mod audio;
mod images;
mod speed;

pub use audio::{AUDIO_PRICING_REVISION, audio};
pub use images::{IMAGE_PRICING_REVISION, images};
pub use speed::{SpeedReport, SpeedSnapshot, speed, speed_report, speed_report_at};
pub use usage_signals::speed_status;

#[derive(Clone, Copy)]
pub struct Filter<'a> {
    pub start_us: Option<i64>,
    pub end_us: Option<i64>,
    pub timezone: chrono_tz::Tz,
    pub projects: &'a [String],
    pub transitions: bool,
    pub theme: &'a str,
    /// Stable range scope; a non-digest is treated as a namespace.
    pub scope: &'a str,
}

impl Filter<'_> {
    // Keep both bounds sargable and bind only present endpoints.
    fn bounds(&self) -> (String, Vec<i64>) {
        let mut clause = String::new();
        let mut args = Vec::new();
        if let Some(t) = self.start_us {
            clause.push_str(" AND f.timestamp_us >= ?");
            args.push(t);
        }
        if let Some(t) = self.end_us {
            clause.push_str(" AND f.timestamp_us < ?");
            args.push(t);
        }
        (clause, args)
    }
}
