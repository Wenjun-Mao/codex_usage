use crate::{
    balance,
    calendar::{Span, local, seconds},
    composition::COLORS,
    reduction,
};
use anyhow::Result;
use chrono::Offset;
use chrono_tz::Tz;
use std::{collections::BTreeMap, fmt::Write};
use usage_account::{Account, Point};
use usage_view::{compact, decimal, escape};

#[derive(Default)]
pub struct Layer {
    pub name: String,
    pub axis: String,
    pub marks: String,
    pub key: String,
    pub warning: String,
}

fn clock(at: i64, tz: Tz) -> String {
    let d = local(at, tz);
    format!(
        "{} (UTC{})",
        d.format("%b %-d, %Y at %H:%M"),
        d.offset().fix()
    )
}
fn remaining(p: &Point) -> String {
    let value = 100. - p.used;
    let label = if value > 0. && value < 0.01 {
        "<0.01".into()
    } else if p.used > 0. && p.used < 0.01 {
        ">99.99".into()
    } else {
        decimal(value, 2, true)
    };
    label + "%"
}
fn weekly_label(p: &Point, time: &str) -> String {
    let account = if p.limit == "codex" {
        "Codex"
    } else {
        &p.limit
    };
    let plan = match p.plan.as_str() {
        "pro" => "Pro",
        "plus" => "Plus",
        "free" => "Free",
        s => s,
    };
    let source = provenance(p)
        .replace("Recovered task snapshot", "Historical task reading")
        .replace("Task snapshot", "Task reading")
        .replace("Live probe", "Live reading");
    format!(
        "{} weekly allowance remaining\n{time}\n{account} · {plan} · {source}\nAccount-wide · right axis",
        remaining(p)
    )
}
fn provenance(p: &Point) -> String {
    p.exported()["provenance"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}
fn attr(s: &str) -> String {
    escape(s).replace('\n', "&#10;")
}

fn unavailable(title: &str) -> String {
    format!(
        r#"<p class="ub-note">{title} overlay unavailable: no supported in-domain captured readings. Original evidence remains inspectable.</p>"#
    )
}

impl Layer {
    pub fn build(account: &Account, span: Span, tz: Tz, kind: &str, brief: bool) -> Result<Self> {
        let mut layer = Self::default();
        match kind {
            "weekly" => layer.weekly(account, span, tz, brief)?,
            "balance" => layer.balance(account, span, tz)?,
            _ => return Ok(layer),
        }
        layer.key = format!(
            r#"<div class="ub-legend ub-meter-legend">{}</div>"#,
            layer.key
        );
        if layer.marks.is_empty() {
            let title = if kind == "weekly" {
                "Weekly"
            } else {
                "Balance"
            };
            layer.warning.insert_str(0, &unavailable(title));
        }
        Ok(layer)
    }
    fn legend(&mut self, label: &str, detail: &str, color: Option<&str>) {
        let swatch = color
            .map(|c| format!(r#"<i class="ub-account-swatch" style="background:{c}"></i>"#))
            .unwrap_or_default();
        let title = attr(detail);
        write!(
            self.key,
            r#"<span tabindex="0" title="{title}" aria-label="{title}">{swatch}{}</span>"#,
            escape(label)
        )
        .unwrap();
    }
    fn dot<T>(
        &mut self,
        span: Span,
        p: &reduction::Sample<T>,
        y: f64,
        latest: bool,
        color: &str,
        text: &str,
    ) {
        let x = span.meter_fraction(p.at) * 720.;
        let r = if latest { "2" } else { "0.65" };
        let title = attr(text);
        write!(self.marks,r#"<circle class="ub-account-point" data-boundary="{}" data-latest="{latest}" data-at="{:.6}" cx="{x:.3}" cy="{y:.3}" r="{r}" fill="{color}" stroke="{color}" role="img" aria-label="{title}"><title>{title}</title></circle>"#,p.boundary,seconds(p.at)).unwrap();
    }
    fn weekly(&mut self, account: &Account, span: Span, tz: Tz, brief: bool) -> Result<()> {
        self.name = "Weekly allowance remaining · account-wide · right axis · 0–100%".into();
        self.axis = "<span>100%</span><span>50%</span><span>0%</span>".into();
        let (points, conflicts) = reduction::weekly(account, span, tz)?;
        let mut series = BTreeMap::new();
        let mut order = Vec::new();
        for p in &points {
            let key = (&p.point.limit, &p.point.plan);
            if series.insert(key, (p, "")).is_none() {
                order.push(key);
            }
        }
        // Colors follow sorted identities, but the legend lists each
        // series at its first capture and reports its latest reading.
        let compact = series.len() == 1;
        for (i, (_, color)) in series.values_mut().enumerate() {
            *color = if i == 0 {
                "var(--text)"
            } else {
                COLORS[(i - 1) % COLORS.len()]
            };
        }
        for key in order {
            let (p, color) = series[&key];
            let value = remaining(p.point);
            let label = if compact && brief {
                format!("{value} remaining")
            } else if compact {
                format!("Latest: {value}")
            } else {
                format!(
                    "{} · weekly · {} · {value} remaining",
                    p.point.limit, p.point.plan
                )
            };
            let detail = weekly_label(p.point, &clock(p.at, tz));
            self.legend(
                &label,
                &format!("Latest capture in selected range\n{detail}"),
                (!compact).then_some(color),
            );
        }
        for p in &points {
            let (last, color) = series[&(&p.point.limit, &p.point.plan)];
            let text = weekly_label(p.point, &clock(p.at, tz));
            self.dot(
                span,
                p,
                180. * p.point.used / 100.,
                last.at == p.at,
                color,
                &text,
            );
        }
        if conflicts {
            self.warning =
                r#"<p class="ub-note">Conflicting account readings excluded from the overlay.</p>"#
                    .into();
        }
        Ok(())
    }
    fn balance(&mut self, account: &Account, span: Span, tz: Tz) -> Result<()> {
        let points = balance::reduce(account.balances(), span, tz)?;
        let Some(last) = points.last() else {
            self.name =
                "Credit balance · account-wide · right axis · observed range, not zero-based"
                    .into();
            self.axis = "<span>Unknown</span><span></span><span></span>".into();
            return Ok(());
        };
        let ambiguous = points
            .iter()
            .rev()
            .take_while(|p| p.at == last.at)
            .any(|p| p.value != last.value || p.point["plan"] != last.point["plan"]);
        let low = points.iter().min_by_key(|p| p.value).unwrap();
        let high = points
            .iter()
            .min_by_key(|p| std::cmp::Reverse(p.value))
            .unwrap();
        let (min, max) = (low.value.unwrap(), high.value.unwrap());
        (self.axis, self.name) = balance::scale(low, high);
        for p in &points {
            let n = p.value.unwrap();
            let y = if max == min {
                90.
            } else {
                180. * ((max - n) as f64 / (max - min) as f64)
            };
            let amount = compact(balance::as_float(n), "credits", true);
            let plan = p.point["plan"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or("Plan unavailable");
            let text = format!(
                "{amount} credits remaining\n{}\n{plan}\nAccount-wide · right axis",
                clock(p.at, tz)
            );
            self.dot(span, p, y, p.at == last.at, "var(--text)", &text);
            if std::ptr::eq(last, p) {
                if ambiguous {
                    self.legend(
                        "Conflicting latest captures",
                        "Latest capture is ambiguous",
                        None,
                    );
                } else {
                    self.legend(
                        &format!("Latest: {amount} credits"),
                        &format!("Latest capture in selected range\n{text}"),
                        None,
                    );
                }
            }
        }
        Ok(())
    }
}

pub fn exact(account: &Account, span: Span, kind: &str) -> Result<String> {
    if kind == "balance" {
        return balance::table(account.balances(), span);
    }
    let mut out = String::from(
        r#"<details><summary>Exact captured allowance readings</summary><div class="table-wrap"><table><thead><tr><th>UTC reading</th><th>Series / source</th><th>Reported used</th><th>Reset Unix seconds</th><th>Reset credits (None = unavailable)</th></tr></thead><tbody>"#,
    );
    let optional = |v: Option<i64>| v.map_or_else(|| "None".into(), |n| n.to_string());
    let mut supported = false;
    let mut conflicts = false;
    reduction::readings(account, span, |p, ambiguous, _| {
        supported |= p.dur == Some(10080) && !p.plan.is_empty() && !ambiguous;
        conflicts |= ambiguous;
        let plan = if p.plan.is_empty() {
            "plan unavailable"
        } else {
            &p.plan
        };
        let duration = p
            .dur
            .map_or_else(|| "duration unavailable".into(), |d| format!("{d} min"));
        write!(out,"<tr><td>{}</td><td>{} / {} / {duration} / slot {} / {}</td><td>{:?}% used</td><td>{}</td><td>{}</td></tr>",escape(&p.stamp),escape(&p.limit),escape(plan),escape(&p.slot),escape(&provenance(p)),p.used,optional(p.reset),optional(p.credits)).unwrap();
        Ok(())
    })?;
    out += "</tbody></table></div></details>";
    if !supported {
        out += &unavailable("Weekly");
    }
    if conflicts {
        out += r#"<p class="ub-note">Conflicting account readings are disclosed in exact inspection, not combined into a weekly meter.</p>"#;
    }
    Ok(out)
}
