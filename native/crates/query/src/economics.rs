use crate::{Event, Totals};
use rustc_hash::FxHashMap as Map;
use serde::Serialize;

#[derive(Default, Debug, Serialize)]
pub struct Coverage {
    pub total_responses: u64,
    pub measured_responses: u64,
    pub total_tokens: i64,
    pub measured_tokens: i64,
}

#[derive(Default, Debug, Serialize)]
pub struct Metrics {
    pub turn_count: usize,
    pub response_count: u64,
    pub token_count: i64,
    pub priced_turn_count: usize,
    pub priced_response_count: u64,
    pub priced_turn_cost_usd: f64,
    pub priced_response_cost_usd: f64,
    pub average_cost_per_response: Option<f64>,
    pub average_cost_per_turn: Option<f64>,
    pub median_cost_per_turn: Option<f64>,
}

#[derive(Default, Debug, Serialize)]
pub struct Economics {
    pub coverage: Coverage,
    pub metrics: Metrics,
}

/// Ordered compensated sum for lists of priced responses, completed turns
/// and daily subtotals. Within a single turn we still use plain addition.
#[derive(Default, Debug)]
pub struct CostSum {
    sum: f64,
    compensation: f64,
}
impl CostSum {
    pub fn add(&mut self, n: f64) {
        let t = self.sum + n;
        self.compensation += if self.sum.abs() >= n.abs() {
            (self.sum - t) + n
        } else {
            (n - t) + self.sum
        };
        self.sum = t;
    }
    pub fn total(&self) -> f64 {
        self.sum + self.compensation
    }
}

#[derive(Default, Debug)]
pub(crate) struct Turns {
    index: Map<(usize, usize, usize), usize>,
    costs: Vec<Option<f64>>,
    responses: CostSum,
    metrics: Metrics,
}
impl Turns {
    pub fn record(&mut self, e: &Event, project: usize) {
        if e.turn.is_empty() || e.value.total() == 0 {
            return;
        }
        let m = &mut self.metrics;
        m.response_count += 1;
        m.token_count += e.value.total();
        let slot = *self
            .index
            .entry((project, e.task_number, e.turn_number))
            .or_insert_with(|| {
                self.costs.push(Some(0.0));
                self.costs.len() - 1
            });
        if e.value.unpriced() > 0 {
            self.costs[slot] = None;
        } else {
            if let Some(c) = self.costs[slot].as_mut() {
                *c += e.value.usd;
            }
            self.responses.add(e.value.usd);
            m.priced_response_count += 1;
        }
    }
    pub fn finish(self, total: &Totals) -> Economics {
        let mut m = self.metrics;
        m.turn_count = self.costs.len();
        let mut priced: Vec<_> = self.costs.into_iter().flatten().collect();
        let mut sum = CostSum::default();
        for &v in &priced {
            sum.add(v);
        }
        m.priced_turn_count = priced.len();
        m.priced_turn_cost_usd = sum.total();
        m.priced_response_cost_usd = self.responses.total();
        if m.priced_response_count > 0 {
            m.average_cost_per_response =
                Some(m.priced_response_cost_usd / m.priced_response_count as f64);
        }
        if !priced.is_empty() {
            let n = priced.len();
            m.average_cost_per_turn = Some(m.priced_turn_cost_usd / n as f64);
            priced.sort_unstable_by(f64::total_cmp);
            m.median_cost_per_turn = Some(if n % 2 == 0 {
                (priced[n / 2 - 1] + priced[n / 2]) / 2.
            } else {
                priced[n / 2]
            });
        }
        Economics {
            coverage: Coverage {
                total_responses: total.responses,
                measured_responses: m.response_count,
                total_tokens: total.total(),
                measured_tokens: m.token_count,
            },
            metrics: m,
        }
    }
}
