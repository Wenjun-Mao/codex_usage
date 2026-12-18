//! A revision-local directory. Keep ownership, all member indices and economic
//! evidence here. The renderer only gets endpoints and the issued page.
use crate::{
    db::Db,
    prices::Prefix,
    quota::{Point, Raw},
    windows,
};
use anyhow::{Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub fn dependency(db: &Db) -> Result<Value> {
    let mut result = None;
    db.each(
        "select epoch,generation,quota_generation from dashboard_preparation_state",
        |r| {
            ensure!(result.is_none(), "duplicate dependency");
            result = Some(json!([r.text(0)?, r.int(1)?, r.int(2)?]));
            Ok(())
        },
    )?;
    result.ok_or_else(|| anyhow::anyhow!("absent dependency"))
}

#[derive(Deserialize)]
pub struct Query {
    kind: String,
    index: i64,
    capture_page: usize,
    capture_order: String,
    uncertain_page: usize,
}

pub struct Bucket {
    pub fields: Value,
    pub members: Vec<usize>,
    pub fits: Vec<usize>,
}

impl Bucket {
    pub fn new(fields: Value) -> Self {
        Self {
            fields,
            members: vec![],
            fits: vec![],
        }
    }

    fn page(
        &self,
        query: &Query,
        selected: bool,
        endpoints: bool,
        captures: &mut BTreeMap<usize, Value>,
        points: &[&Point],
    ) -> Result<Value> {
        let size = self.members.len();
        let mut take = BTreeMap::new();
        if endpoints || selected {
            ensure!(size > 0, "empty visible owner");
            take.insert(0, self.members[0]);
            take.insert(size - 1, self.members[size - 1]);
        }
        if selected {
            let i = query
                .capture_page
                .checked_mul(100)
                .ok_or_else(|| anyhow::anyhow!("page overflow"))?;
            ensure!(i < size, "no captures on page");
            let begin = if query.capture_order == "newest" {
                (size - i).saturating_sub(100)
            } else {
                i
            };
            let end = if query.capture_order == "newest" {
                size - i
            } else {
                size.min(begin + 100)
            };
            take.extend((begin..end).map(|p| (p, self.members[p])));
        }
        for &id in take.values() {
            captures.entry(id).or_insert_with(|| points[id].exported());
        }
        let mut out = self.fields.clone();
        out["fit_indices"] = json!(self.fits);
        out["capture_indices"] = json!({"size":size,"values":take});
        Ok(out)
    }
}

pub(crate) struct Directory {
    key: Value,
    by_time: Vec<usize>,
    periods: Vec<Bucket>,
    uncertain: Vec<Bucket>,
    cross: Vec<usize>,
    windows: Vec<Value>,
    sizes: Vec<usize>,
}

fn by_time(raw: &Raw) -> Vec<usize> {
    // Python's insertion order is stable for equal time, limit and slot.
    let mut ids = raw.distinct.clone();
    for run in ids.chunk_by_mut(|a, b| raw.points[*a].t == raw.points[*b].t) {
        run.sort_by(|a, b| {
            let (p, q) = (&raw.points[*a], &raw.points[*b]);
            (&p.limit, &p.slot).cmp(&(&q.limit, &q.slot))
        });
    }
    ids
}

impl Directory {
    pub(crate) fn build(
        prefix: &Prefix,
        raw: &Raw,
        anchors: &[Point],
        complete: bool,
        key: Value,
    ) -> Result<Self> {
        let by_time = by_time(raw);
        let points: Vec<_> = by_time.iter().map(|&i| &raw.points[i]).collect();
        let mut periods = crate::reset::detect(&points, anchors, prefix.0.last().map(|p| p.0));
        let mut owners = vec![usize::MAX; raw.points.len()];
        let mut assign = |buckets: &[Bucket], offset: usize| -> Result<()> {
            for (id, bucket) in buckets.iter().enumerate() {
                for &i in &bucket.members {
                    let owner = &mut owners[by_time[i]];
                    ensure!(*owner == usize::MAX, "duplicate member");
                    *owner = offset + id;
                }
            }
            Ok(())
        };
        assign(&periods, 0)?;
        let mut uncertain =
            crate::lanes::unowned(&points, anchors, |i| owners[by_time[i]] == usize::MAX);
        for (i, bucket) in uncertain.iter().enumerate() {
            for &index in &bucket.members {
                let owner = &mut owners[by_time[index]];
                ensure!(*owner == usize::MAX, "duplicate diagnostic member");
                *owner = periods.len() + i;
            }
        }
        ensure!(
            by_time.iter().all(|&i| owners[i] != usize::MAX),
            "unowned capture"
        );
        let mut cross = Vec::new();
        let mut sizes = Vec::new();
        let windows = windows::included(&raw.calibration(), prefix, complete, |members| {
            let index = sizes.len();
            sizes.push(members.len());
            // Windows borrow elements from this exact immutable vector, never
            // lookalike copies. Validate identity before using a position.
            let owner = |p: &Point| {
                let pos = (std::ptr::from_ref(p).addr() - raw.points.as_ptr().addr())
                    / size_of::<Point>();
                assert!(std::ptr::eq(p, &raw.points[pos]) && owners[pos] != usize::MAX);
                owners[pos]
            };
            let bucket = owner(members[0]);
            if members.iter().any(|p| owner(p) != bucket) {
                cross.push(index)
            } else if bucket < periods.len() {
                periods[bucket].fits.push(index)
            } else {
                uncertain[bucket - periods.len()].fits.push(index)
            }
        });
        crate::reset::value(&mut periods, &windows, prefix, complete)?;
        Ok(Self {
            key,
            by_time,
            periods,
            uncertain,
            cross,
            windows,
            sizes,
        })
    }

    pub(crate) fn page(&self, raw: &Raw, q: &Query) -> Result<Value> {
        ensure!(matches!(
            q.kind.as_str(),
            "" | "cross" | "periods" | "uncertain"
        ));
        ensure!(matches!(q.capture_order.as_str(), "oldest" | "newest"));
        ensure!(q.uncertain_page <= i32::MAX as usize);
        let mut captures = BTreeMap::new();
        let first = q.uncertain_page * 12;
        let points: Vec<_> = self.by_time.iter().map(|&i| &raw.points[i]).collect();
        let mut show = |owners: &[Bucket], name: &str| -> Result<Vec<Value>> {
            owners
                .iter()
                .enumerate()
                .map(|(i, b)| {
                    b.page(
                        q,
                        q.kind == name && q.index == i as i64,
                        name == "uncertain" && (first..first + 12).contains(&i),
                        &mut captures,
                        &points,
                    )
                })
                .collect()
        };
        let periods = show(&self.periods, "periods")?;
        let uncertain = show(&self.uncertain, "uncertain")?;
        Ok(json!({
            "identity":self.key,"windows":self.windows,"sizes":self.sizes,"count":points.len(),
            "reset_history":{"captures":captures,"periods":periods,"uncertain":uncertain,
                "cross_boundary_fit_indices":self.cross,"kind":"reset-period-economics-v1"}
        }))
    }
}
