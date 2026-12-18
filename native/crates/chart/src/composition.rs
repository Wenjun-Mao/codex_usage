use crate::{
    calendar::Bucket,
    detail::Row,
    navigation::{Navigation, State},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
};
use usage_query::{BreakdownCell, Group, Totals, Usage};
use usage_view::{color, compact, decimal, escape};

pub const COLORS: [&str; 7] = [
    "#087ea4", "#bf4565", "#24896e", "#a57515", "#7855b6", "#df6c32", "#56859c",
];

pub fn metric(t: &Totals, unit: &str) -> f64 {
    match unit {
        "tokens" => t.total() as f64,
        "credits" => t.credits,
        _ => t.usd,
    }
}

pub fn unknown(t: &Totals, unit: &str) -> bool {
    match unit {
        "tokens" => false,
        "credits" => t.unknown_credits != 0,
        _ => t.unknown_usd != 0,
    }
}

fn in_source_order(group: &Group) -> impl Iterator<Item = (&str, &Totals)> {
    let mut models = group.models.iter().collect::<Vec<_>>();
    models.sort_by_key(|(_, value)| value.first_seen);
    models
        .into_iter()
        .map(|(name, model)| (name.as_str(), &model.total))
}

pub struct Ranking<'a> {
    top: Vec<(&'a str, &'a Group)>,
    pub other: BTreeSet<&'a str>,
    rest: Vec<(&'a str, &'a Group)>,
}
impl<'a> Ranking<'a> {
    pub fn new(data: &'a Usage, unit: &str) -> Self {
        let mut top = data
            .projects
            .iter()
            .map(|(p, g)| (p.as_str(), g))
            .collect::<Vec<_>>();
        top.sort_unstable_by(|(a, x), (b, y)| {
            let order = if unit == "tokens" {
                y.total.total().cmp(&x.total.total())
            } else {
                metric(&y.total, unit).total_cmp(&metric(&x.total, unit))
            };
            order.then_with(|| a.cmp(b))
        });
        let rest = top.split_off(10.min(top.len()));
        let other = rest.iter().map(|&(k, _)| k).collect();
        Self { top, other, rest }
    }

    pub fn render(&self, nav: &mut Navigation, data: &Usage) -> String {
        let state = nav.state;
        let unit = &state.metric;
        // Other follows rank order, then each project's source order,
        // retaining the first occurrence when several share a model.
        let mut other = BTreeMap::<&str, Totals>::new();
        let mut keys = Vec::new();
        for (_, g) in &self.rest {
            for (name, value) in in_source_order(g) {
                other
                    .entry(name)
                    .or_insert_with(|| {
                        keys.push(name);
                        Totals::default()
                    })
                    .add(value);
            }
        }
        let mut total = Totals::default();
        for &name in &keys {
            total.add(&other[name]);
        }
        let maximum = self
            .top
            .first()
            .map_or(0., |(_, g)| metric(&g.total, unit))
            .max(metric(&total, unit));
        let maximum = if maximum == 0. { 1. } else { maximum };
        let mut out = String::new();
        for (key, g) in &self.top {
            let link = nav.project(key, &g.label);
            out += &rank(link, &g.label, &g.total, in_source_order(g), unit, maximum);
        }
        if !self.other.is_empty() {
            let link = nav.link(
                "Other",
                State {
                    project: String::new(),
                    detail: "other".into(),
                    ..state.clone()
                },
            );
            out += &rank(
                link,
                "Other",
                &total,
                keys.into_iter().map(|m| (m, &other[m])),
                unit,
                maximum,
            );
        }
        out += r#"<div class="ub-legend">"#;
        for name in data.all.models.keys() {
            write!(
                out,
                r#"<span><i style="background:{}"></i>{}</span>"#,
                color(name),
                escape(name)
            )
            .unwrap();
        }
        out + "</div>"
    }
}

fn rank<'a>(
    link: String,
    label: &str,
    t: &Totals,
    models: impl Iterator<Item = (&'a str, &'a Totals)>,
    unit: &str,
    maximum: f64,
) -> String {
    let mut out = format!(r#"<div class="ub-rank">{link}<div class="ub-stack">"#);
    for (name, total) in models {
        let v = metric(total, unit);
        write!(
            out,
            r#"<span style="width:{:.6}%;background:{}" title="{} | {}: {} {unit}"></span>"#,
            v / maximum * 100.,
            color(name),
            escape(label),
            escape(name),
            escape(&compact(v, unit, true))
        )
        .unwrap();
    }
    let v = metric(t, unit);
    let missing = if unknown(t, unit) { " + unknown" } else { "" };
    let excluded = if unit == "cost" && t.excluded != 0 {
        " + excluded"
    } else {
        ""
    };
    write!(
        out,
        r#"</div><strong title="{}">{}{missing}{excluded}</strong></div>"#,
        escape(&decimal(v, 2, false)),
        escape(&compact(v, unit, true))
    )
    .unwrap();
    out
}

// None is the synthetic Other group. No user-provided project key can
// collide with it, including the old "__other_projects__" sentinel.
pub type Key<'a> = Option<&'a str>;

pub fn display(v: f64, unit: &str) -> String {
    compact(v, unit, unit != "cost")
        + match unit {
            "tokens" => " tokens",
            "credits" => " credits",
            _ => "",
        }
}

#[derive(Default)]
pub struct Bar<'a> {
    pub segments: Vec<(Key<'a>, f64)>,
    pub total: f64,
    pub incomplete: bool,
    pub details: String,
}

// Match sum(values.values()) in the reference chart. This only affects
// the displayed total, its hit area and axis; no segment is rounded.
fn stack_total(parts: &[(Key<'_>, f64)]) -> f64 {
    let (mut total, mut correction) = (0., 0.);
    for &(_, value) in parts {
        let next = total + value;
        correction += if total >= value {
            (total - next) + value
        } else {
            (value - next) + total
        };
        total = next;
    }
    total + correction
}

#[test]
fn contributions_on_a_tick_do_not_inflate_the_axis() {
    let parts = [(Some("segment"), 0.1); 15];
    assert!(parts.iter().map(|(_, v)| *v).sum::<f64>() > 1.5);
    assert_eq!(stack_total(&parts), 1.5);
    assert_eq!(crate::axis::ceiling(stack_total(&parts)), 1.5);
}

impl<'a> Bar<'a> {
    fn compose(
        raw: &BTreeMap<&'a str, BreakdownCell>,
        state: &State,
        ranking: &Ranking,
        legend: &BTreeMap<Key<'a>, Legend<'a>>,
    ) -> Self {
        let mut bar = Self::default();
        let group_other = state.group == "project" && state.project.is_empty();
        let mut other_index = None;
        let unit = &state.metric;
        // Format the pre-grouping evidence once per bucket. Only the
        // additive stack and its hover rows collapse projects into Other.
        let mut parts = raw.iter().collect::<Vec<_>>();
        parts.sort_by_key(|(_, cell)| cell.first_seen);
        for (&key, cell) in parts {
            let t = &cell.total;
            let value = metric(t, unit);
            bar.incomplete |= unknown(t, unit) || unit == "cost" && t.excluded != 0;
            if !bar.details.is_empty() {
                bar.details += "; ";
            }
            write!(
                bar.details,
                "{}: {}",
                legend[&Some(key)].name,
                display(value, unit)
            )
            .unwrap();
            if group_other && ranking.other.contains(key) {
                let index = *other_index.get_or_insert_with(|| {
                    bar.segments.push((None, 0.));
                    bar.segments.len() - 1
                });
                bar.segments[index].1 += value;
            } else {
                bar.segments.push((Some(key), value));
            }
        }
        bar.total = stack_total(&bar.segments);
        bar
    }
}

pub struct Legend<'a> {
    pub name: &'a str,
    pub color: String,
}

pub struct Composition<'a> {
    pub bars: Vec<Bar<'a>>,
    pub legend: BTreeMap<Key<'a>, Legend<'a>>,
    pub rows: Vec<Row<'a>>,
}
impl<'a> Composition<'a> {
    pub fn new(state: &State, buckets: &'a [Bucket], data: &'a Usage, ranking: &Ranking) -> Self {
        let models = state.group == "model";
        let filter = &state.project;
        let mut legend = BTreeMap::new();
        if models {
            for name in data.all.models.keys() {
                legend.insert(
                    Some(name.as_str()),
                    Legend {
                        name,
                        color: color(name),
                    },
                );
            }
        } else {
            for (i, (key, g)) in data.projects.iter().enumerate() {
                legend.insert(
                    Some(key.as_str()),
                    Legend {
                        name: &g.label,
                        color: COLORS[i % 7].into(),
                    },
                );
            }
            legend.insert(
                None,
                Legend {
                    name: "Other",
                    color: "var(--model-7)".into(),
                },
            );
        }
        let mut rows = vec![];
        let mut bars = Vec::with_capacity(buckets.len());
        for b in buckets {
            let mut raw = BTreeMap::<&str, BreakdownCell>::new();
            let mut add = |key: &'a str, value: &BreakdownCell| {
                raw.entry(key).or_default().merge(value);
            };
            if let Some(day) = data.days.get(&b.day) {
                if filter.is_empty() && b.slot.is_none() {
                    for (name, total) in if models { &day.models } else { &day.projects } {
                        add(name, total);
                    }
                } else {
                    for (slot, projects) in &day.occurrences {
                        if b.slot.is_some_and(|s| s != *slot) {
                            continue;
                        }
                        for (project, values) in projects {
                            if !filter.is_empty() && filter != project {
                                continue;
                            }
                            for (name, cell) in values {
                                add(if models { name } else { project }, cell);
                                if b.slot.is_some() {
                                    rows.push(Row {
                                        project,
                                        label: &data.projects[project].label,
                                        model: name,
                                        hour: &b.key,
                                        total: &cell.total,
                                    });
                                }
                            }
                        }
                    }
                }
            }
            if !models && !filter.is_empty() && state.daily() && raw.is_empty() {
                raw.insert(
                    data.projects.get_key_value(filter).unwrap().0,
                    BreakdownCell::default(),
                );
            }
            bars.push(Bar::compose(&raw, state, ranking, &legend));
        }
        if !models {
            let visible = bars
                .iter()
                .flat_map(|b| b.segments.iter().map(|&(k, _)| k))
                .collect::<BTreeSet<_>>();
            legend.retain(|k, _| visible.contains(k));
        }
        rows.sort_unstable_by_key(|r| (r.project, r.model, r.hour));
        Self { bars, legend, rows }
    }
}
