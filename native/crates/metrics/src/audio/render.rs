use super::{Group, Status, Summary};
use std::fmt::Write;
use usage_view::{decimal, escape, number};

fn duration(ms: u64, count: u64) -> String {
    if count == 0 {
        return "Unknown".into();
    }
    let seconds = number(ms / 1_000);
    if ms.is_multiple_of(1_000) {
        return format!("{seconds} s");
    }
    let fraction = format!("{:03}", ms % 1_000);
    format!("{seconds}.{} s", fraction.trim_end_matches('0'))
}

fn clips(n: u64) -> String {
    format!("{} {}", number(n), if n == 1 { "clip" } else { "clips" })
}

fn usd(value: f64) -> String {
    format!(
        "est. ${}",
        decimal(value, if value < 1.0 { 6 } else { 2 }, true)
    )
}

fn metric(html: &mut String, label: &str, value: String, note: &str) {
    write!(html, "<div><dt>{label}</dt><dd>{}</dd>", escape(&value)).unwrap();
    if !note.is_empty() {
        write!(html, "<small>{}</small>", escape(note)).unwrap();
    }
    html.push_str("</div>");
}

fn metrics(html: &mut String, s: &Summary) {
    let outcomes = [
        (s.attempted_count, "attempted"),
        (s.failed_count, "failed"),
        (s.unverified_count, "unverified"),
        (s.unpriced_output_count, "unpriced"),
    ]
    .into_iter()
    .filter(|(n, _)| *n > 0)
    .map(|(n, label)| format!("{} {label}", number(n)))
    .collect::<Vec<_>>()
    .join(", ");
    let mut requested_note = String::new();
    if s.requested_count > 0 && s.requested_count < s.output_count {
        requested_note = format!("Known for {}", clips(s.requested_count));
    }
    let elapsed = duration(s.elapsed_ms, s.elapsed_count);
    let mut elapsed_note = String::new();
    if s.elapsed_count > 0 && s.elapsed_count < s.operation_count {
        elapsed_note = format!(
            "{} of {} calls",
            number(s.elapsed_count),
            number(s.operation_count)
        );
    }
    html.push_str(r#"<dl class="image-activity-metrics">"#);
    if s.estimate.is_none() {
        metric(html, "Operations", number(s.operation_count), "");
    }
    metric(html, "Completed clips", number(s.output_count), &outcomes);
    metric(
        html,
        "Requested duration",
        duration(s.requested_ms, s.requested_count),
        &requested_note,
    );
    if let Some(e) = &s.estimate {
        let basis = if e.output_count < s.output_count {
            format!(
                "{} requested for {}",
                duration(e.requested_ms, e.output_count),
                clips(e.output_count)
            )
        } else {
            String::new()
        };
        metric(html, "API equivalent", usd(e.api_usd), &basis);
        metric(
            html,
            "Standard credits",
            format!("est. {}", decimal(e.credits, 4, true)),
            "",
        );
        write!(
            html,
            concat!(
                r#"</dl><div class="image-estimates"><span>Estimated audio output (Realtime equivalent)</span>"#,
                "<span><b>{}</b> tokens</span>"
            ),
            number(e.output_tokens)
        ).unwrap();
        if s.elapsed_count > 0 {
            write!(html, "<span>Tool elapsed: <b>{elapsed}</b>").unwrap();
            if !elapsed_note.is_empty() {
                write!(html, " ({elapsed_note})").unwrap();
            }
            html.push_str("</span>");
        }
        html.push_str("</div>");
    } else {
        metric(html, "Tool elapsed", elapsed, &elapsed_note);
        html.push_str("</dl>");
    }
}

pub(super) fn section(total: &Summary, projects: &[Group], status: Status) -> String {
    if total.operation_count == 0 {
        return String::new();
    }
    let mut html = String::from(concat!(
        r#"<section class="section audio-activity" data-report-section="audio-activity" aria-labelledby="audio-activity-heading">"#,
        r#"<div class="image-activity-heading"><div><h2 id="audio-activity-heading">Audio Generation</h2></div>"#,
        r#"<span class="image-activity-source">Separate accounting</span></div>"#
    ));
    if status != Status::Complete && total.output_count > 0 {
        html.push_str(
            r#"<p class="muted">Audio coverage is incomplete. Earlier clips may be missing.</p>"#,
        );
    }
    metrics(&mut html, total);
    if total.estimate.is_some() {
        html.push_str(concat!(
            r#"<details class="image-assumptions"><summary>Estimate basis</summary><p class="muted">"#,
            "Requested seconds, not verified clip length or tool elapsed time. ",
            "Extensions use only newly requested audio. ",
            "20 Realtime output tokens per second at $64 per million tokens and 25 Standard credits per dollar. ",
            "These estimates are not measured usage or account debits and are excluded from other totals.</p></details>"
        ));
    }
    html.push_str(
        r#"<div class="image-activity-projects" aria-label="Audio generation by project">"#,
    );
    for project in projects {
        let s = &project.summary;
        write!(
            html,
            concat!(
                r#"<details class="image-activity-project"><summary><span>{}</span>"#,
                r#"<span class="image-activity-project-summary">{}"#
            ),
            escape(&project.label),
            clips(s.output_count)
        )
        .unwrap();
        if s.requested_count > 0 {
            write!(
                html,
                " \u{b7} {} requested",
                duration(s.requested_ms, s.requested_count)
            )
            .unwrap();
        }
        if let Some(e) = &s.estimate {
            write!(html, " \u{b7} {}", usd(e.api_usd)).unwrap();
        }
        html.push_str("</span></summary>");
        metrics(&mut html, s);
        html.push_str("</details>");
    }
    html + "</div></section>"
}
