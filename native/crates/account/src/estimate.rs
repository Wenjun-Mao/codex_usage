//! Percentage-bin regression. Match Python's ordered, compensated sum and
//! float power route: a one-bit difference is a differential failure.
use crate::prices::Prefix;
use crate::quota::Point;
use serde_json::{Value, json};

fn sum(values: impl Iterator<Item = f64>) -> f64 {
    let (mut high, mut low) = (0.0_f64, 0.0);
    for x in values {
        let t = high + x;
        low += if high.abs() >= x.abs() {
            (high - t) + x
        } else {
            (x - t) + high
        };
        high = t;
    }
    if low == 0. { high } else { high + low }
}
fn sq(x: f64) -> f64 {
    x.powf(std::hint::black_box(2.0))
}

fn percentile(a: &[f64], fraction: f64) -> f64 {
    let i = (a.len() - 1) as f64 * fraction;
    let b = i as usize;
    a[b] + (a[(b + 1).min(a.len() - 1)] - a[b]) * (i - b as f64)
}

pub struct Gates {
    pub complete: bool,
    pub completed: bool,
    pub ambiguous: bool,
}

pub fn estimate(points: &[&Point], prefix: &Prefix, gates: Gates) -> (Value, bool) {
    let start = points.first().map_or((0.0, 0), |p| prefix.through(p.t));
    let mut bins: [Vec<f64>; 101] = std::array::from_fn(|_| Vec::new());
    let (mut min, mut max) = (0.0_f64, 0.0_f64);
    let mut priced = true;
    for point in points {
        let (v, u) = prefix.through(point.t);
        priced = u == start.1;
        let c = v - start.0;
        min = min.min(c);
        max = max.max(c);
        bins[point.used.round_ties_even() as usize].push(c);
    }
    let pairs: Vec<_> = bins
        .iter_mut()
        .enumerate()
        .filter(|(_, vs)| !vs.is_empty())
        .map(|(i, vs)| {
            vs.sort_unstable_by(f64::total_cmp);
            let m = vs.len() / 2;
            let y = if vs.len().is_multiple_of(2) {
                (vs[m - 1] + vs[m]) / 2.
            } else {
                vs[m]
            };
            (i as f64, y)
        })
        .collect();
    let n = pairs.len();
    let span = if n > 0 {
        (pairs[n - 1].0 - pairs[0].0) as i64
    } else {
        0
    };
    let insufficient = || {
        (
            json!({"confidence":"insufficient","value":null,"span":span,"bins":n,
        "r_squared":0,"sensitivity_ratio":null,"cost_span":0}),
            priced,
        )
    };
    // Segmentation retains at most one observation per literal timestamp.
    if n < 5 || span < 10 {
        return insufficient();
    }
    let ax = sum(pairs.iter().map(|p| p.0)) / n as f64;
    let ay = sum(pairs.iter().map(|p| p.1)) / n as f64;
    let xx = sum(pairs.iter().map(|p| sq(p.0 - ax)));
    let slope = sum(pairs.iter().map(|p| (p.0 - ax) * (p.1 - ay))) / xx;
    let yy = sum(pairs.iter().map(|p| sq(p.1 - ay)));
    if slope <= 0. || yy <= 0. {
        return insufficient();
    }
    let residual = sum(pairs.iter().map(|p| sq(p.1 - (ay + slope * (p.0 - ax)))));
    let r2 = (1. - residual / yy).max(0.);
    let mut slopes = Vec::new();
    for (i, &(x, y)) in pairs.iter().enumerate() {
        for &(b, c) in &pairs[i + 1..] {
            slopes.push((c - y) / (b - x));
        }
    }
    slopes.sort_unstable_by(f64::total_cmp);
    let p10 = percentile(&slopes, 0.1);
    let ratio = (p10 > 0.).then(|| percentile(&slopes, 0.9) / p10);
    let mut confidence = "Low/provisional";
    if priced
        && gates.complete
        && gates.completed
        && points
            .iter()
            .all(|p| !p.plan.is_empty() && p.dur.is_some_and(|d| d != 0))
        && let Some(q) = ratio
    {
        if span >= 50 && n >= 10 && r2 >= 0.98 && q <= 1.15 && !gates.ambiguous {
            confidence = "High";
        } else if span >= 20 && n >= 5 && r2 >= 0.95 && q <= 1.35 {
            confidence = "Medium";
        }
    }
    (
        json!({"confidence":confidence,"value":priced.then_some(slope*100.),"span":span,
        "bins":n,"r_squared":r2,"sensitivity_ratio":ratio,"cost_span":max-min}),
        priced,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compensated_sum() {
        assert_eq!(sum([1.0e16, 1., -1.0e16].into_iter()), 1.);
        assert_eq!(percentile(&[2., 4., 8.], 0.75), 6.);
    }
}
