//! Seed retained rows directly. Each test owns its ledger, clock and dashboard.
use anyhow::Result;
use chrono::{DateTime, Utc};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use usage_dashboard::Dashboard;
use usage_query::Query;

pub struct Event<'a> {
    pub project: &'a str,
    pub role: &'a str,
    pub turn: &'a str,
    pub model: &'a str,
    pub stamp: &'a str,
    pub input: i64,
    pub cached: i64,
    pub write: i64,
    pub output: i64,
}

pub fn event(model: &str, input: i64) -> Event<'_> {
    Event {
        project: "demo",
        role: "root",
        turn: "turn",
        model,
        stamp: "2026-10-09T10:00:00Z",
        input,
        cached: 0,
        write: 0,
        output: 0,
    }
}

pub struct Ledger {
    dir: tempfile::TempDir,
    dashboard: Dashboard,
    pub now: DateTime<Utc>,
    pub zone: &'static str,
}

impl Ledger {
    pub fn new(rows: &[Event], extra: impl FnOnce(&Connection) -> Result<()>) -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let mut db = usage_ledger::open_writer(&dir.path().join("private/test.db"))?;
        let tx = db.transaction()?;
        tx.execute_batch("
            insert into ledger_sources values(1,'s','test','dir','active','1','2',10,1,'',null,0,0,'','');
            insert into ledger_generations values(1,1,'g',1,'trusted',10,1,'','',0,'','');
        ")?;
        for (i, e) in rows.iter().enumerate() {
            let id = i64::try_from(i + 1)?;
            let task = format!("{}:{}", e.project, e.role);
            tx.execute(
                "insert into ledger_projects
                select ?1,?2,?2,'[]','' where not exists
                (select 1 from ledger_projects where project_key=?2)",
                params![id, e.project],
            )?;
            tx.execute("insert into ledger_contexts select project_id,project_key,project_id,'','','','','','[]'
                from ledger_projects where project_id=?", [id])?;
            tx.execute("insert into ledger_tasks select ?1,'',?2,?1,project_id,'','','' from ledger_projects
                where project_key=?3 and not exists(select 1 from ledger_tasks where task_id=?1)",
                params![task,e.role,e.project])?;
            tx.execute(
                "insert into ledger_models(model_key) select ? where not exists
                (select 1 from ledger_models where model_key=?1)",
                [e.model],
            )?;
            let at = e.stamp.parse::<DateTime<Utc>>()?;
            tx.execute("insert into ledger_usage_events
                select ?1,1,?1,?2,?3,?4,?5,model_id,project_id,'',?6,?7,?8,?9,?10,0,?7+?10
                from ledger_models cross join ledger_projects where model_key=?11 and project_key=?12",
                params![id,e.stamp,at.timestamp_micros(),task,e.turn,e.role,e.input,e.cached,e.write,e.output,e.model,e.project])?;
        }
        tx.execute(
            "update ledger_generations set record_count=?",
            [i64::try_from(rows.len())?],
        )?;
        extra(&tx)?;
        usage_ledger::advance(&tx)?;
        tx.commit()?;
        Ok(Self {
            dir,
            dashboard: Dashboard::default(),
            now: "2026-10-09T12:00:00Z".parse()?,
            zone: "UTC",
        })
    }

    pub fn report(&mut self, query: &Query) -> Result<Value> {
        self.dashboard.report(
            &self.dir.path().join("private/test.db"),
            &json!({"timezone":self.zone}),
            query,
            self.now,
        )
    }
}

pub fn range(kind: &str) -> Query {
    Query::from([("range".into(), vec![kind.into()])])
}

pub fn between<'a>(text: &'a str, start: &str, end: &str) -> &'a str {
    text.split_once(start)
        .unwrap_or_else(|| panic!("missing {start}"))
        .1
        .split_once(end)
        .unwrap_or_else(|| panic!("missing {end} after {start}"))
        .0
}

pub fn contains(text: &str, parts: &[&str]) {
    for part in parts {
        assert!(text.contains(part), "missing {part}");
    }
}
