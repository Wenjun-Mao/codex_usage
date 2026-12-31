//! One composition per aggregate, outside the two ranked chart projections.
//! Rates, long-context decisions and missing evidence stay event-local.
use crate::summary::{fixed_cost_html, share};
use std::fmt::Write;
use usage_query::{RankBy, Totals, Usage};
use usage_view::{escape, number};

fn discount(t: &Totals) -> String {
    let reads = t.tokens[1];
    let gap = reads - t.covered_reads;
    let coverage = format!(
        "{} of {} reads priced",
        number(t.covered_reads),
        number(reads)
    );
    if reads == 0 {
        return "<p class=\"muted\">No cached reads · $0.00 discount</p>".into();
    }
    if t.covered_reads == 0 {
        return format!("<p class=\"muted\">Cache read discount unavailable · {coverage}</p>");
    }
    let less = fixed_cost_html(t.read_discount, gap, reads, 4);
    let original = t.usd + t.read_discount;
    let before = fixed_cost_html(original, t.unpriced(), t.total(), 4);
    let reduction = if original > 0. {
        let scope = if t.unpriced() > 0 {
            " of priced cost"
        } else {
            ""
        };
        format!(
            r#"<span>{:.1}% reduction{scope}</span>"#,
            share(t.read_discount, original)
        )
    } else {
        String::new()
    };
    format!(
        r#"<div class="read-discount"><span>Cache read discount <strong>{less}</strong></span>{reduction}<span>Without discount <strong>{before}</strong></span><span class="muted">{coverage}</span></div>"#
    )
}

fn parts(t: &Totals) -> String {
    if t.inconsistent {
        return r#"<p class="notice warn">Inconsistent token components. Composition and cache read discount unavailable.</p>"#.into();
    }
    let [input, read, write, output, _, _] = t.tokens;
    let counts = [input - read - write, read, write, output];
    let mut stack = String::new();
    let mut lines = String::new();
    let labels = [
        "Regular input",
        "Cached input",
        "Cache write (reported)",
        "Output",
    ];
    for (i, label) in labels.into_iter().enumerate() {
        let amount = t.usd_parts[i];
        let unknown = t.unknown_usd_parts[i];
        let cost = fixed_cost_html(amount, unknown, counts[i], 4);
        let pct = share(amount, t.usd);
        let ratio = if t.usd <= 0. || (unknown > 0 && unknown == counts[i]) {
            "&mdash;".into()
        } else {
            format!("{pct:.1}%")
        };
        write!(stack, r#"<i class="part-{i}" style="width:{pct:.6}%"></i>"#).unwrap();
        write!(lines,r#"<div><span><i class="part-{i}"></i>{label}</span><span>{} tokens</span><strong>{cost}</strong><span>{ratio}</span></div>"#, number(counts[i])).unwrap();
    }
    let note = if t.unpriced() > 0 {
        r#"<p class="muted">Shares use only priced amounts.</p>"#
    } else {
        ""
    };
    let less = discount(t);
    format!(
        r#"<div class="composition"><div class="part-track" aria-hidden="true">{stack}</div><div class="part-values">{lines}</div>{note}{less}</div>"#
    )
}

pub fn render(data: &Usage) -> String {
    if data.all.total.responses == 0 {
        return String::new();
    }
    let mut s = String::from(
        r#"<section class="section composition-section" data-report-section="cost-composition"><h2>API cost composition</h2>"#,
    );
    s.push_str(&parts(&data.all.total));
    s.push_str(r#"<p class="muted">At each event’s API rates, replacing only cached reads with regular input. Not subscription savings. Reasoning is included in output.</p>"#);
    for (scope, rows) in [
        (
            "project",
            RankBy::ApiCost
                .projects(data)
                .into_iter()
                .map(|(_, g)| (g.label.as_str(), &g.total))
                .collect::<Vec<_>>(),
        ),
        (
            "model",
            RankBy::ApiCost
                .models(data)
                .into_iter()
                .map(|(k, m)| (k, &m.total))
                .collect(),
        ),
    ] {
        write!(
            s,
            r#"<details class="composition-list"><summary>Cost by {scope} · {}</summary>"#,
            number(rows.len())
        )
        .unwrap();
        for (label, t) in rows {
            write!(
                s,
                r#"<details><summary><strong>{}</strong> · {}</summary>{}</details>"#,
                escape(label),
                fixed_cost_html(t.usd, t.unpriced(), t.total(), 4),
                parts(t)
            )
            .unwrap();
        }
        s.push_str("</details>");
    }
    s.push_str("</section>");
    s
}
