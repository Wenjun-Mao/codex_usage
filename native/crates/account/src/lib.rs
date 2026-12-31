//! Account calculations run on the caller's read transaction. Only selected
//! chart points and requested history pages reach a renderer.
mod calendar;
mod continuity;
mod credits;
mod db;
pub mod diagnostics;
mod estimate;
mod history;
mod identity;
mod lanes;
mod pace;
mod prices;
mod quota;
mod reset;
mod reuse;
mod series;
mod status;
mod windows;
#[cfg(feature = "work-counters")]
pub mod work;

use anyhow::{Result, ensure};
use db::Db;
use rusqlite::Connection;
use serde_json::{Value, json};

pub use identity::{legacy_report_revision, pricing_revision};
pub use prices::{Charge, Model, Prices};
pub use quota::Point;

pub const RATES: &str = include_str!("../data/rates.json");
pub const PRICING_AS_OF: &str = "2026-12-11";

pub fn price_book(connection: &Connection) -> Result<Prices> {
    Prices::load(&Db(connection))
}

pub fn coverage(connection: &Connection) -> Result<Value> {
    status::coverage(&Db(connection))
}

pub fn images(connection: &Connection) -> Result<Value> {
    status::images(&Db(connection))
}

pub fn allowance(connection: &Connection, now: i64) -> Result<Value> {
    Ok(status::probe(&Db(connection), now)?.0)
}

pub fn dependency(connection: &Connection) -> Result<Value> {
    history::dependency(&Db(connection))
}

#[derive(Default)]
pub struct Engine {
    file_id: String,
    memo: reuse::Memo,
    scratch: prices::Scratch,
    prior: Option<Current>,
}

struct Current {
    key: Value,
    report: Value,
    evidence: Value,
    balances: Vec<(f64, Value)>,
    directory: Option<history::Directory>,
}

/// Valid only inside an Engine::visit call and on one snapshot.
pub struct Account<'a> {
    raw: &'a quota::Raw,
    current: &'a mut Current,
    anchors: &'a [Point],
    complete: bool,
    prices: &'a Prices,
    prefix: &'a prices::Prefix,
}

impl Account<'_> {
    pub fn prices(&self) -> &Prices {
        self.prices
    }

    pub fn report(&self) -> &Value {
        &self.current.report
    }

    pub fn evidence(&self) -> &Value {
        &self.current.evidence
    }

    pub fn points(&self, start: f64, end: f64) -> impl Iterator<Item = &Point> {
        let raw = self.raw;
        let pos = |limit| raw.by_time.partition_point(|&i| raw.points[i].t < limit);
        raw.by_time[pos(start)..pos(end.max(start))]
            .iter()
            .map(|&i| &raw.points[i])
    }

    pub fn balances(&self) -> &[(f64, Value)] {
        &self.current.balances
    }

    pub fn history(&mut self, query: &Value) -> Result<Value> {
        let page = serde_json::from_value(query.clone())?;
        if self.current.directory.is_none() {
            self.current.directory = Some(history::Directory::build(
                self.prefix,
                self.raw,
                self.anchors,
                self.complete,
                self.current.key.clone(),
            )?);
        }
        self.current
            .directory
            .as_ref()
            .expect("directory built")
            .page(self.raw, &page)
    }
}

pub struct Snapshot<'a> {
    pub connection: &'a Connection,
    pub file_id: &'a str,
    pub revision: i64,
    pub complete: bool,
    pub now: i64,
}

impl Engine {
    pub fn visit<T>(
        &mut self,
        input: Snapshot<'_>,
        render: impl FnOnce(&mut Account<'_>) -> Result<T>,
    ) -> Result<T> {
        ensure!(
            !input.connection.is_autocommit(),
            "account requires a pinned ledger transaction"
        );
        if self.file_id != input.file_id || input.file_id.is_empty() {
            *self = Self {
                file_id: input.file_id.to_owned(),
                ..Self::default()
            };
        }
        let db = Db(input.connection);
        let prices = Prices::load(&db)?;
        let (authority, anchors) = status::probe(&db, input.now)?;
        let token = history::dependency(&db).unwrap_or(Value::Null);
        let phases: Vec<_> = anchors
            .iter()
            .map(|p| {
                (
                    p.t > input.now as f64,
                    p.t + 3600. < input.now as f64,
                    p.reset.is_some_and(|t| t <= input.now),
                )
            })
            .collect();
        let key = json!([
            input.revision,
            token,
            input.complete,
            authority["active_buckets"],
            authority["probe_status"],
            phases
        ]);
        let mut stats = json!({});
        let raw = self.memo.read(&db, !token.is_null(), &mut stats)?;
        let mut current = match self
            .prior
            .take()
            .filter(|p| p.key == key && stats["reuse"] == "unchanged")
        {
            Some(mut p) => {
                p.report["status"] = authority;
                p
            }
            None => {
                prices.fill(&db, &mut self.scratch)?;
                let prefix = &self.scratch.prefix;
                let data = raw.calibration();
                let (cycles, observed) = series::prepare(&data, &anchors)?;
                let (cycle, reason) = series::weekly(input.now, &authority, &anchors, &cycles);
                let fits = windows::summaries(&data, prefix, input.complete);
                let rates = pace::fit(&anchors, &cycles, &data, prefix, &fits, input.complete)?;
                let (credits, balances) = credits::read(&db)?;
                Current {
                    key,
                    evidence: json!({"cycle":cycle,"reason":reason,"windows":observed}),
                    report: windows::report(fits, authority, credits, rates),
                    balances,
                    directory: None,
                }
            }
        };
        let output = render(&mut Account {
            raw: &raw,
            current: &mut current,
            anchors: &anchors,
            complete: input.complete,
            prices: &prices,
            prefix: &self.scratch.prefix,
        });
        if self.memo.retain(raw) && self.scratch.reusable() && output.is_ok() {
            self.prior = Some(current);
        } else {
            self.scratch = Default::default();
        }
        output
    }
}

#[cfg(test)]
#[path = "../test-support/gaps.rs"]
mod gaps;
