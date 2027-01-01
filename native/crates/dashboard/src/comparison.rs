use crate::{
    coverage::ProjectCoverage,
    summary::{cost_html, covered, share, tenths},
    tables,
    temporal::{empty, no_data},
};
use std::fmt::Write;
use usage_metrics::SpeedReport;
use usage_query::{Group, RankBy, Totals, Usage};
use usage_view::{escape, number, slot};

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

fn buckets(data: &Usage, rank: RankBy) -> Vec<Bucket<'_>> {
    let mut names = rank
        .models(data)
        .into_iter()
        .map(|(k, _)| k)
        .collect::<Vec<_>>();
    let mut others = names.split_off(7.min(names.len()));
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
        let mut label = String::from("Other");
        while bs.iter().any(|b| b.label == label) {
            label.push_str(" (grouped)");
        }
        bs.push(Bucket {
            names: others,
            label,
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

fn value(t: &Totals, compact: bool, all: &Totals) -> String {
    let tokens = short(t.total());
    let cost = cost_html(t, 2);
    let credits = covered(chart_credits(t.credits), t.unknown_credits, t.total());
    let mut v = if compact {
        format!(
            concat!(
                r#"<span class="comparison-tokens">{}</span>"#,
                r#"<span class="comparison-divider"> | </span>"#,
                r#"<span class="comparison-cost">{}</span>"#,
                r#"<span class="comparison-divider"> | </span>"#,
                r#"<span>{} cr</span>"#,
            ),
            tokens, cost, credits
        )
    } else {
        format!("{tokens} | {cost} | {credits} cr")
    };
    if t.unpriced() > 0 {
        write!(v, " | {} API excl.", short(t.unpriced())).unwrap();
    }
    if t.unknown_credits > 0 {
        write!(v, " | {} no credit", short(t.unknown_credits)).unwrap();
    }
    let tokens = share(t.total() as f64, all.total() as f64);
    let cost = cost_share(t, all);
    let basis = if all.unpriced() > 0 && cost != "N/A" {
        " known"
    } else {
        ""
    };
    write!(v,r#"<small class="overview-share"><span class="for-cost">{cost}{basis}</span><span class="for-tokens">{tokens:.1}%</span></small>"#).unwrap();
    v
}

fn cost_share(t: &Totals, project: &Totals) -> String {
    if project.usd == 0. || (t.total() > 0 && t.unpriced() == t.total()) {
        return "N/A".into();
    }
    format!("{:.1}%", share(t.usd, project.usd))
}

fn cost_contribution(t: &Totals, project: &Totals) -> String {
    let pct = cost_share(t, project);
    if pct == "N/A" {
        return "Project API cost share unavailable".into();
    }
    let known = if project.unpriced() > 0 { "known " } else { "" };
    format!("{pct} of {known}project API cost")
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
    write!(v, " | {}", cost_html(t, 4)).unwrap();
    if let Some(p) = p {
        write!(v, " | {}", cost_contribution(t, p)).unwrap();
    }
    let credits = covered(chart_credits(t.credits), t.unknown_credits, t.total());
    write!(v, " | {credits} credits").unwrap();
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
    let title = "Model mix by selected metric";
    if bs.is_empty() {
        return empty(title, &no_data(partial, ""), compact);
    }
    let rows: Vec<_> = bs.iter().map(|b| b.sum(&data.all, None)).collect();
    let scale = rows.iter().fold(Scale::default(), Scale::max);
    let mut html = format!(r#"<div class="model-mix-chart" role="group" aria-label="{title}">"#);
    for (b, t) in bs.iter().zip(&rows) {
        let label = &b.label;
        let tip = detail(t, None);
        write!(html,r#"<div class="model-mix-row"><span class="breakdown-bar-label">{label}</span><div class="model-mix-track"><span class="model-mix-fill model-color-slot-{}" style="{}" tabindex="0" aria-label="{label}, {}"><span class="chart-tooltip" aria-hidden="true"><span class="chart-tooltip-main">{label}</span><span class="chart-tooltip-detail">{tip}</span></span></span></div><span class="breakdown-bar-value">{}</span></div>"#,b.color,scale.widths(t),tip.replace(" | ",", "),value(t, compact, &data.all.total)).unwrap();
    }
    html.push_str("</div>");
    html
}

fn role(html: &mut String, g: &Group, bs: &[Bucket], i: usize, scale: &Scale, partial: bool) {
    let (kind, label) = if i == 0 {
        ("root", "Root tasks")
    } else {
        ("subagent", "Subagents")
    };
    let project = escape(&g.label);
    let t = &g.roles[i];
    let token_share = share(t.total() as f64, g.total.total() as f64);
    let cost_share = cost_share(t, &g.total);
    write!(html, r#"<div class="project-role-cell project-role-cell-{kind}" role="cell" data-role-label="{label}""#).unwrap();
    if t.total() == 0 {
        let none = if partial {
            "no verified usage"
        } else {
            "no usage"
        };
        write!(html, r#" aria-label="{project} {label}, {none}""#).unwrap();
    }
    write!(html, r#"><div class="project-role-metric"><span class="project-role-metric-total">{}</span><span aria-hidden="true">|</span><span class="project-role-metric-cost">{}</span><span aria-hidden="true">|</span><span class="project-role-share project-role-token-share">{token_share:.1}%</span><span class="project-role-share project-role-cost-share">{cost_share}</span></div><div class="project-role-track">"#, short(t.total()), cost_html(t, 2)).unwrap();
    if t.total() == 0 {
        html.push_str("</div></div>");
        return;
    }
    write!(html, r#"<div class="project-role-fill" style="{}"><div class="project-role-group" role="group" aria-label="{project} {label}, {} tokens, {}, {token_share:.1}% of project tokens, {}">"#, scale.widths(t), number(t.total()), cost_html(t, 4), cost_contribution(t, &g.total)).unwrap();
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

fn projects(
    data: &Usage,
    bs: &[Bucket],
    rank: RankBy,
    coverage: &ProjectCoverage,
    compact: bool,
) -> String {
    let title = "Top projects by selected metric";
    let mut groups = rank.projects(data);
    groups.truncate(12);
    if groups.is_empty() {
        return empty(title, &no_data(!coverage.headline.is_empty(), ""), compact);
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
        write!(html,r#"<div class="project-breakdown-row" role="row" data-project-key="{}"><span class="breakdown-bar-label" role="rowheader">{}"#,escape(key),escape(&g.label)).unwrap();
        if let Some(day) = coverage.pending_roots.get(key) {
            write!(html, r#"<small class="project-pending" title="Latest verified entry in pending root files: {day}. Missing dates are unknown.">History pending</small>"#).unwrap();
        }
        html.push_str("</span>");
        for (i, scale) in scale.iter().enumerate() {
            role(&mut html, g, bs, i, scale, !coverage.headline.is_empty());
        }
        write!(
            html,
            r#"<span class="breakdown-bar-value" role="cell">{}</span></div>"#,
            value(&g.total, compact, &data.all.total)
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

// Keep the details and controls unique. Only the bounded charts can differ in
// membership or reading order; CSS removes the inactive one from focus and layout.
fn variants(cost: String, tokens: String) -> String {
    if cost == tokens {
        return cost;
    }
    format!(
        r#"<div data-comparison-metric="cost">{cost}</div><div data-comparison-metric="tokens">{tokens}</div>"#
    )
}

pub const SELECTOR: &str = r#"<section class="usage-comparison" aria-label="Usage chart comparison"><input class="comparison-scale-input" type="radio" name="usage-chart-scale" id="compare-scale-tokens" value="tokens"><input class="comparison-scale-input" type="radio" name="usage-chart-scale" id="compare-scale-cost" value="cost" checked><div class="comparison-scale-toolbar"><span class="comparison-scale-label">Overview</span><span class="comparison-scale-options" role="group" aria-label="Compare chart bars by"><label for="compare-scale-tokens">Tokens</label><label for="compare-scale-cost">API cost</label></span></div>"#;

pub fn render(
    data: &Usage,
    speed: &SpeedReport,
    coverage: &ProjectCoverage,
    compact: bool,
) -> String {
    let notice = &coverage.notice;
    let partial = !coverage.headline.is_empty();
    let cost = buckets(data, RankBy::ApiCost);
    let tokens = buckets(data, RankBy::Tokens);
    let mut projects = variants(
        projects(data, &cost, RankBy::ApiCost, coverage, compact),
        projects(data, &tokens, RankBy::Tokens, coverage, compact),
    );
    if data.projects.len() > 12 {
        write!(
            projects,
            r#"<p class="muted">Top 12 of {} projects. All projects in Token Accounting.</p>"#,
            number(data.projects.len())
        )
        .unwrap();
    }
    let project_table = tables::folded(tables::aggregate("Project", data, partial));
    let models = variants(
        models(data, &cost, partial, compact),
        models(data, &tokens, partial, compact),
    );
    let composition = crate::composition::render(data);
    let model_table = tables::folded(tables::models(data, speed, partial));
    format!(
        r#"<div class="comparison-charts"><section class="section" data-report-section="project-breakdown"><h2>Project Breakdown</h2><p class="muted section-help">Root task token usage includes side chats stored in the parent task.</p>{notice}<div class="chart-scroll tooltip-chart-scroll">{projects}</div>{project_table}</section>{composition}<section class="section" data-report-section="model-mix"><h2>Model Mix</h2><div class="chart-scroll tooltip-chart-scroll">{models}</div>{model_table}</section></div></section>"#
    )
}
