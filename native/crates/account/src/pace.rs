use crate::calendar::{micros, seconds};
use crate::prices::Prefix;
use crate::quota::Point;
use crate::series::Cycle;
use crate::windows;
use anyhow::{Result, ensure};
use chrono::{DateTime, SecondsFormat};
use serde_json::{Value, json};

struct Sample {
    name: &'static str,
    horizon: Option<i64>,
    span: f64,
    count: usize,
    movement: f64,
    gap: f64,
    corrections: usize,
}

impl Sample {
    fn recent(a: &Point, c: &Cycle, name: &'static str, seconds: i64) -> Self {
        let items = &c.recent[c.recent.partition_point(|p| p.t < a.t - seconds as f64)..];
        let mut gap = 0.0_f64;
        let mut corrections = 0;
        for row in items.windows(2) {
            gap = gap.max(row[1].t - row[0].t);
            corrections += usize::from(row[1].used < row[0].used);
        }
        Self {
            name,
            horizon: Some(seconds),
            count: items.len(),
            gap,
            corrections,
            span: items.first().map_or(0., |p| a.t - p.t),
            movement: items.first().map_or(0., |p| a.used - p.used),
        }
    }

    fn cycle(a: &Point, c: &Cycle) -> Self {
        Self {
            name: "Cycle",
            horizon: None,
            count: c.count,
            gap: c.state.gap,
            corrections: c.state.corrections,
            span: c.first.map_or(0., |p| a.t - p.t),
            movement: c.first.map_or(0., |p| a.used - p.used),
        }
    }

    fn direct_reason(&self, c: &Cycle) -> &'static str {
        let (n, span) = if self.name == "Daily" {
            (5, 10800.)
        } else {
            (3, 1800.)
        };
        if self.count == 0 {
            c.state.boundary
        } else if self.count < n {
            "too few observations"
        } else if self.span < span {
            "short observed span"
        } else if self.horizon.is_some() && self.gap > span {
            "observation gap"
        } else if self.movement < 2. {
            "insufficient signed movement"
        } else {
            ""
        }
    }

    fn project(
        &self,
        a: &Point,
        c: &Cycle,
        price: &Prefix,
        reference: &Value,
        complete: bool,
    ) -> Result<Value> {
        let start = a.t - self.span;
        let (cost, unpriced) = price.period(start, a.t);
        let mut why = if c.first.is_none() {
            c.state.boundary
        } else if c.state.full.is_some() {
            "reported-full cost cutoff"
        } else if !complete {
            "incomplete local coverage"
        } else if reference.is_null() {
            "no compatible priced reference"
        } else if self.span <= 0. {
            "no observed elapsed time"
        } else if unpriced > 0 {
            "unpriced period usage"
        } else if !cost.is_finite() || cost < 0. {
            "invalid period cost"
        } else {
            ""
        };
        let mut method = "direct meter";
        let mut billed = None;
        let direct = self.direct_reason(c);
        let mut rate = direct
            .is_empty()
            .then(|| self.movement / (self.span / 3600.));
        if why.is_empty() {
            let estimate = 100. * cost / reference["value"].as_f64().unwrap() / (self.span / 3600.);
            if estimate.is_finite() {
                rate = Some(estimate);
                method = "calibrated cost";
                billed = Some(cost);
            } else {
                why = "invalid calibrated rate";
            }
        }
        let reason = if rate.is_none() {
            format!("{why}; direct meter: {direct}")
        } else {
            String::new()
        };
        let exhaustion = rate
            .filter(|v| *v > 0.)
            .map(|v| a.t + (100. - a.used) / v * 3600.);
        let reset_balance = rate
            .zip(a.reset)
            .map(|(v, r)| 100. - a.used - v * (r as f64 - a.t) / 3600.);
        let mut value = json!({"limit_id":a.limit,"duration_minutes":a.dur,
            "name":self.name,"horizon_seconds":self.horizon,"span_seconds":self.span,
            "observations":self.count,"movement":self.movement,"rate":rate,"gap_seconds":self.gap,
            "reason":reason,"boundary":c.state.boundary,"conflicts":c.state.conflicts,
            "corrections":self.corrections,"anchor":a.t,"reset":a.reset,"used":a.used,
            "exhaustion":exhaustion,"reset_balance":reset_balance,"method":method,"reference":reference,
            "cost":billed,"coverage_complete":complete,"calibrated_reason":why,
            "unpriced_tokens":unpriced,"observed_start":null});
        if c.first.is_some() {
            let zone = *DateTime::parse_from_rfc3339(&a.stamp)?.offset();
            let dt = DateTime::from_timestamp_micros((start * 1e6).round_ties_even() as i64)
                .ok_or_else(|| anyhow::anyhow!("invalid observed start"))?
                .with_timezone(&zone);
            let precision = if dt.timestamp_subsec_micros() == 0 {
                SecondsFormat::Secs
            } else {
                SecondsFormat::Micros
            };
            value["observed_start"] = dt.to_rfc3339_opts(precision, false).into();
        }
        Ok(value)
    }
}

pub fn fit(
    anchors: &[Point],
    cycles: &[Cycle],
    points: &[&Point],
    prefix: &Prefix,
    windows: &[Value],
    complete: bool,
) -> Result<Vec<Value>> {
    ensure!(anchors.len() == cycles.len(), "missing series");
    #[cfg(feature = "work-counters")]
    crate::work::record(|c| c.pace_fits += 1);
    let mut latest = 0.0_f64;
    for w in windows {
        latest = latest.max(seconds(micros(w["end"].as_str().unwrap())?));
    }
    anchors
        .iter()
        .zip(cycles)
        .map(|(a, c)| {
            let causal;
            let available = if latest > a.t {
                let n = points.partition_point(|p| p.t <= a.t);
                causal = windows::summaries(&points[..n], prefix, complete);
                &causal[..]
            } else {
                windows
            };
            let reference = windows::reference(available, a, c.state.plan)?;
            let methods = [
                Sample::recent(a, c, "Recent", 3600),
                Sample::recent(a, c, "Daily", 86400),
                Sample::cycle(a, c),
            ];
            methods
                .iter()
                .map(|s| s.project(a, c, prefix, &reference, complete))
                .collect::<Result<Vec<_>>>()
                .map(Value::Array)
        })
        .collect()
}
