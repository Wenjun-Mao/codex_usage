//! Shared synthetic account input. Exercise the schema, ordered price prefix,
//! account engine, paged history and renderer without a collector or user home.
use anyhow::Result;
use chrono::{DateTime, Duration, Utc};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use usage_account::{Account, Engine, Snapshot};
use usage_query::Selection;

pub fn at(hour: f64) -> DateTime<Utc> {
    "2026-10-01T00:00:00Z".parse::<DateTime<Utc>>().unwrap()
        + Duration::microseconds((hour * 3.6e9).round() as i64)
}

pub fn seconds(hour: f64) -> i64 {
    at(hour).timestamp()
}

#[derive(Clone, Copy)]
pub struct Reading {
    pub hour: f64,
    pub used: f64,
    pub limit: &'static str,
    pub plan: &'static str,
    pub slot: &'static str,
    pub minutes: i64,
    pub reset: Option<i64>,
    pub credits: Option<i64>,
    pub balance: Option<&'static str>,
    pub unlimited: bool,
    pub diagnostic: &'static str,
    pub partial: bool,
}

pub fn point(hour: f64, used: f64) -> Reading {
    Reading {
        hour,
        used,
        limit: "codex",
        plan: "pro",
        slot: "primary",
        minutes: 10080,
        reset: Some(seconds(168.)),
        credits: Some(3),
        balance: None,
        unlimited: false,
        diagnostic: "",
        partial: false,
    }
}

impl Reading {
    pub fn deadline(mut self, hour: f64) -> Self {
        self.reset = Some(seconds(hour));
        self
    }

    fn insert(self, db: &Connection, id: usize, source: &str, provenance: &str) -> Result<()> {
        let key = format!("capture:{id}");
        db.execute(
            "insert into quota_observations values(?1,?2,?2,1,?3,?4,?5,?6,?7,?8,?9,null)",
            params![
                key,
                at(self.hour).to_rfc3339(),
                self.limit,
                self.slot,
                self.plan,
                self.used,
                self.minutes,
                self.reset,
                self.credits
            ],
        )?;
        db.execute(
            "insert into quota_provenance values(?,?,?)",
            params![key, source, provenance],
        )?;
        Ok(())
    }
}

pub struct Case {
    pub live: Vec<Reading>,
    pub tasks: Vec<Reading>,
    pub extra_buckets: Vec<Reading>,
    pub costs: Vec<(f64, i64)>,
    pub unpriced: Vec<(f64, i64)>,
    pub complete: bool,
    pub failed_probe: bool,
    pub timezone: &'static str,
    pub age: i64,
}

pub fn case(live: impl Into<Vec<Reading>>) -> Case {
    Case {
        live: live.into(),
        tasks: vec![],
        extra_buckets: vec![],
        costs: vec![],
        unpriced: vec![],
        complete: true,
        failed_probe: false,
        timezone: "UTC",
        age: 0,
    }
}

pub struct Output {
    pub report: Value,
    pub page: Value,
    pub html: String,
    pub raw: Vec<Value>,
}

impl Output {
    pub fn rates(&self) -> &[Value] {
        let rates = self.report["paces"][0].as_array().unwrap();
        assert_eq!(rates.len(), 3);
        rates
    }

    pub fn periods(&self) -> &[Value] {
        self.page["reset_history"]["periods"].as_array().unwrap()
    }
}

impl Case {
    fn seed(&self, db: &Connection) -> Result<()> {
        db.execute_batch("
            insert into ledger_sources values(1,'s','test','dir','active','1','2',10,1,'',null,0,0,'','');
            insert into ledger_generations values(1,1,'g',1,'trusted',10,1,'','',0,'','');
            insert into ledger_projects values(1,'project','Project','[]','');
            insert into ledger_contexts values(1,'ctx',1,'','','','','','[]');
            insert into ledger_tasks values('test','','root','test',1,'','','');
            insert into ledger_models values(1,'gpt-5.6'),(2,'unpriced-test');
        ")?;
        for (i, p) in self.live.iter().enumerate() {
            let id = i + 1;
            db.execute(
                "insert into quota_reads values(?,null,?,?,null,?)",
                params![
                    i64::try_from(id)?,
                    at(p.hour).to_rfc3339(),
                    p.plan,
                    if p.partial { "partial" } else { "" }
                ],
            )?;
            p.insert(db, id, &format!("read:{id}"), "live")?;
            if p.balance.is_some() || p.unlimited || !p.diagnostic.is_empty() {
                db.execute(
                    "insert into credit_observations values(?,?,1,?,?)",
                    params![i64::try_from(id)?, p.balance, p.unlimited, p.diagnostic],
                )?;
            }
        }
        let n = self.live.len();
        if self.failed_probe {
            db.execute(
                "insert into quota_reads values(null,null,?,'',null,'probe_failed')",
                [at(self.live.last().unwrap().hour).to_rfc3339()],
            )?;
        }
        for (i, p) in self.extra_buckets.iter().enumerate() {
            p.insert(db, n + i + 1, &format!("read:{n}"), "live")?;
        }
        for (i, p) in self.tasks.iter().enumerate() {
            p.insert(
                db,
                n + self.extra_buckets.len() + i + 1,
                "synthetic",
                "parsed",
            )?;
        }
        // At this fixed date, gpt-5.6 output costs $20/M. Keep unknown
        // tokens in separate events even when their timestamps coincide.
        let priced = self.costs.iter().map(|&(h, usd)| (h, 1, usd * 50_000));
        let missing = self.unpriced.iter().map(|&(h, n)| (h, 2, n));
        for (i, (h, model, tokens)) in priced.chain(missing).enumerate() {
            let stamp = at(h);
            db.execute(
                "insert into ledger_usage_events values
                (?1,1,?1,?2,?3,'test','turn',?4,1,'','root',0,0,0,?5,0,?5)",
                params![
                    i64::try_from(i + 1)?,
                    stamp.to_rfc3339(),
                    stamp.timestamp_micros(),
                    model,
                    tokens
                ],
            )?;
        }
        db.execute(
            "update ledger_generations set record_count=?",
            [i64::try_from(self.costs.len() + self.unpriced.len())?],
        )?;
        Ok(())
    }

    pub fn visit<T>(
        &self,
        check: impl FnOnce(&mut Account<'_>, &Selection, &Connection) -> Result<T>,
    ) -> Result<T> {
        let dir = tempfile::tempdir()?;
        let mut db = usage_ledger::open_writer(&dir.path().join("private/synthetic.db"))?;
        let tx = db.transaction()?;
        self.seed(&tx)?;
        let revision = usage_ledger::advance(&tx)?;
        tx.commit()?;
        let read = db.transaction()?;
        let now = at(self.live.last().unwrap().hour) + Duration::seconds(self.age);
        let selection =
            Selection::parse(&Default::default(), &json!({"timezone":self.timezone}), now)?;
        let snapshot = Snapshot {
            connection: &read,
            file_id: "synthetic",
            revision,
            complete: self.complete,
            now: now.timestamp(),
        };
        Engine::default().visit(snapshot, |account| check(account, &selection, &read))
    }

    pub fn run(&self) -> Result<Output> {
        self.visit(|account, selection, _| {
            let report = account.report().clone();
            let raw = account
                .points(0., f64::INFINITY)
                .map(|p| p.exported())
                .collect();
            let mut page = account.history(&json!({"kind":"","index":-1,"capture_page":0,
                "capture_order":"newest","uncertain_page":0}))?;
            // Request actual member IDs; the overview emits only counts.
            for (i, period) in page["reset_history"]["periods"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .enumerate()
            {
                let detail = account
                    .history(&json!({"kind":"periods","index":i,"capture_page":0,
                    "capture_order":"newest","uncertain_page":0}))?;
                *period = detail["reset_history"]["periods"][i].clone();
            }
            let (html, _) =
                usage_dashboard::render_allowance(account, selection, "synthetic", None, "eager")?;
            assert_eq!(account.report(), &report);
            Ok(Output {
                report,
                page,
                html,
                raw,
            })
        })
    }
}
