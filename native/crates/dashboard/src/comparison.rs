use crate::{
    summary::{share, tenths},
    tables,
    temporal::{empty, no_data},
};
use std::fmt::Write;
use usage_metrics::SpeedReport;
use usage_query::{Group, Totals, Usage};
use usage_view::{escape, model_order, number, slot};

struct Bucket<'a> {
    names: Vec<&'a str>,
    label: String,
    color: u8,
}

impl Bucket<'_> {
    fn sum(&self, g: &Group, role: Option<usize>) -> Totals {
        let mut t = Totals::default();
        for m in self.names.iter().filter_map(|k| g.models.get(*k)) {
            t.add(role.map_or(&m.total, |i| &m.roles[i]));
        }
        t
    }
}

fn buckets(data: &Usage) -> Vec<Bucket<'_>> {
    let mut names = data
        .models()
        .into_iter()
        .map(|(k, _)| k)
        .collect::<Vec<_>>();
    let mut others = names.split_off(7.min(names.len()));
    names.sort_by_cached_key(|k| model_order(k));
    let mut bs = names
        .into_iter()
        .map(|k| Bucket {
            names: vec![k],
            label: escape(k),
            color: slot(k),
        })
        .collect::<Vec<_>>();
    if !others.is_empty() {
        others.sort_unstable();
        bs.push(Bucket {
            names: others,
            label: "Other".into(),
            color: 7,
        });
    }
    bs
}

fn short(n: i64) -> String {
    for (scale, label) in [(1_000_000_000, "B"), (1_000_000, "M"), (1000, "K")] {
        if n >= scale {
            return format!("{:.1}{label}", n as f64 / scale as f64);
        }
    }
    n.to_string()
}

// Comparison charts have a fixed-width scale. Accounting tables keep
// the finer precision of the underlying credit estimate.
fn chart_credits(n: f64) -> String {
    if n >= 1000. {
        number(format!("{n:.0}"))
    } else {
        tenths(n)
    }
}

fn value(t: &Totals, compact: bool) -> String {
    let tokens = short(t.total());
    let credits = chart_credits(t.credits);
    let mut v = if compact {
        format!(
            concat!(
                r#"<span class="comparison-tokens">{}</span>"#,
                r#"<span class="comparison-divider"> | </span>"#,
                r#"<span class="comparison-cost">${:.2}</span>"#,
                r#"<span class="comparison-divider"> | </span>"#,
                r#"<span>{} cr</span>"#,
            ),
            tokens, t.usd, credits
        )
    } else {
        format!("{tokens} | ${:.2} | {credits} cr", t.usd)
    };
    if t.unpriced() > 0 {
        write!(v, " | {} API excl.", short(t.unpriced())).unwrap();
    }
    if t.unknown_credits > 0 {
        write!(v, " | {} no credit", short(t.unknown_credits)).unwrap();
    }
    v
}

fn detail(t: &Totals, p: Option<&Totals>) -> String {
    let mut v = format!("{} tokens", number(t.total()));
    if let Some(p) = p {
        write!(
            v,
            " | {:.1}% of project tokens",
            share(t.total() as f64, p.total() as f64)
        )
        .unwrap();
    }
    write!(v, " | ${:.4}", t.usd).unwrap();
    if let Some(p) = p {
        write!(v, " | {:.1}% of project API cost", share(t.usd, p.usd)).unwrap();
    }
    write!(v, " | {} credits", chart_credits(t.credits)).unwrap();
    if t.unpriced() > 0 {
        write!(v, " | {} API-excluded", number(t.unpriced())).unwrap();
    }
    if t.unknown_credits > 0 {
        write!(v, " | {} without credit rates", number(t.unknown_credits)).unwrap();
    }
    v
}

#[derive(Default)]
struct Scale {
    tokens: i64,
    usd: f64,
}
impl Scale {
    fn max(mut self, t: &Totals) -> Self {
        self.tokens = self.tokens.max(t.total());
        self.usd = self.usd.max(t.usd);
        self
    }
    fn widths(&self, t: &Totals) -> String {
        format!(
            "--token-width:{:.4}%;--cost-width:{:.4}%",
            share(t.total() as f64, self.tokens as f64),
            share(t.usd, self.usd)
        )
    }
}

fn models(data: &Usage, bs: &[Bucket], partial: bool, compact: bool) -> String {
    let title = "Model mix by total tokens";
    if bs.is_empty() {
        return empty(title, &no_data(partial, ""), compact);
    }
    let rows: Vec<_> = bs.iter().map(|b| b.sum(&data.all, None)).collect();
    let scale = rows.iter().fold(Scale::default(), Scale::max);
    let mut html = format!(r#"<div class="model-mix-chart" role="group" aria-label="{title}">"#);
    for (b, t) in bs.iter().zip(&rows) {
        let label = &b.label;
        let tip = detail(t, None);
        write!(html,r#"<div class="model-mix-row"><span class="breakdown-bar-label">{label}</span><div class="model-mix-track"><span class="model-mix-fill model-color-slot-{}" style="{}" tabindex="0" aria-label="{label}, {}"><span class="chart-tooltip" aria-hidden="true"><span class="chart-tooltip-main">{label}</span><span class="chart-tooltip-detail">{tip}</span></span></span></div><span class="breakdown-bar-value">{}</span></div>"#,b.color,scale.widths(t),tip.replace(" | ",", "),value(t, compact)).unwrap();
    }
    html.push_str("</div>");
    html
}

fn role(html: &mut String, g: &Group, bs: &[Bucket], i: usize, scale: &Scale) {
    let (kind, label) = if i == 0 {
        ("root", "Root tasks")
    } else {
        ("subagent", "Subagents")
    };
    let project = escape(&g.label);
    let t = &g.roles[i];
    let token_share = share(t.total() as f64, g.total.total() as f64);
    let cost_share = share(t.usd, g.total.usd);
    write!(html, r#"<div class="project-role-cell project-role-cell-{kind}" role="cell" data-role-label="{label}""#).unwrap();
    if t.total() == 0 {
        write!(html, r#" aria-label="{project} {label}, no usage""#).unwrap();
    }
    write!(html, r#"><div class="project-role-metric"><span class="project-role-metric-total">{}</span><span aria-hidden="true">|</span><span class="project-role-metric-cost">${:.2}</span><span aria-hidden="true">|</span><span class="project-role-share project-role-token-share">{token_share:.1}%</span><span class="project-role-share project-role-cost-share">{cost_share:.1}%</span></div><div class="project-role-track">"#, short(t.total()), t.usd).unwrap();
    if t.total() == 0 {
        html.push_str("</div></div>");
        return;
    }
    write!(html, r#"<div class="project-role-fill" style="{}"><div class="project-role-group" role="group" aria-label="{project} {label}, {} tokens, ${:.4}, {token_share:.1}% of project tokens, {cost_share:.1}% of project API cost">"#, scale.widths(t), number(t.total()), t.usd).unwrap();
    let inside = Scale::default().max(t);
    for b in bs {
        let part = b.sum(g, Some(i));
        if part.total() == 0 {
            continue;
        }
        let tip = detail(&part, Some(&g.total));
        let name = &b.label;
        write!(html,r#"<span class="model-segment model-color-slot-{}" style="{}" tabindex="0" aria-label="{project}, {label}, {name}, {}"><span class="chart-tooltip" aria-hidden="true"><strong>{project} · {label} · {name}</strong><span>{tip}</span></span></span>"#,b.color,inside.widths(&part),tip.replace(" | ",", ")).unwrap();
    }
    html.push_str("</div></div></div></div>");
}

fn projects(data: &Usage, bs: &[Bucket], partial: bool, compact: bool) -> String {
    let title = "Top projects by total tokens";
    let mut groups = data.by_tokens();
    groups.truncate(12);
    if groups.is_empty() {
        return empty(title, &no_data(partial, ""), compact);
    }
    let scale = [0, 1].map(|i| {
        groups
            .iter()
            .map(|(_, p)| &p.roles[i])
            .fold(Scale::default(), Scale::max)
    });
    let mut html = format!(
        r#"<div class="project-breakdown-chart" role="group" aria-label="{title}"><div class="project-breakdown-matrix" role="table" aria-label="{title}"><div class="project-breakdown-header" role="row"><span class="project-column-heading" role="columnheader">Project</span><span class="role-column-heading" role="columnheader">Root tasks</span><span class="role-column-heading" role="columnheader">Subagents</span><span class="project-total-heading" role="columnheader">Total</span></div>"#
    );
    for (key, g) in groups {
        write!(html,r#"<div class="project-breakdown-row" role="row" data-project-key="{}"><span class="breakdown-bar-label" role="rowheader">{}</span>"#,escape(key),escape(&g.label)).unwrap();
        for (i, scale) in scale.iter().enumerate() {
            role(&mut html, g, bs, i, scale);
        }
        write!(
            html,
            r#"<span class="breakdown-bar-value" role="cell">{}</span></div>"#,
            value(&g.total, compact)
        )
        .unwrap();
    }
    html.push_str(r#"</div><div class="model-legend" aria-label="Model colors">"#);
    for b in bs {
        write!(html,r#"<span class="model-legend-item"><span class="model-swatch" aria-hidden="true"><span class="model-color-slot-{}"></span></span>{}</span>"#,b.color,b.label).unwrap();
    }
    html.push_str("</div></div>");
    html
}

pub fn render(data: &Usage, speed: &SpeedReport, notice: &str, compact: bool) -> String {
    let partial = !notice.is_empty();
    let bs = buckets(data);
    let projects = projects(data, &bs, partial, compact);
    let project_table = tables::folded(tables::aggregate("Project", data, partial));
    let models = models(data, &bs, partial, compact);
    let model_table = tables::folded(tables::models(data, speed, partial));
    format!(
        r#"<section class="usage-comparison" aria-label="Usage chart comparison"><input class="comparison-scale-input" type="radio" name="usage-chart-scale" id="compare-scale-tokens" value="tokens"><input class="comparison-scale-input" type="radio" name="usage-chart-scale" id="compare-scale-cost" value="cost" checked><div class="comparison-scale-toolbar"><span class="comparison-scale-label">Compare by</span><span class="comparison-scale-options" role="group" aria-label="Compare chart bars by"><label for="compare-scale-tokens">Tokens</label><label for="compare-scale-cost">API cost</label></span></div><div class="comparison-charts"><section class="section" data-report-section="project-breakdown"><h2>Project Breakdown</h2><p class="muted section-help">Root task token usage includes side chats stored in the parent task.</p>{notice}<div class="chart-scroll tooltip-chart-scroll">{projects}</div>{project_table}</section><section class="section" data-report-section="model-mix"><h2>Model Mix</h2><div class="chart-scroll tooltip-chart-scroll">{models}</div>{model_table}</section></div></section><!-- observed-speed -->"#
    )
}
