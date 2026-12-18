use crate::{
    allowance::allowance,
    contract::{Handles, fields, ids, invalid, limit, scalar_fields, stamp, string},
    projection::{self, DIMENSIONS},
    snapshots::{Observation, Store},
};
use anyhow::Result;
use chrono::{DateTime, SecondsFormat, Utc};
use rusqlite::{Connection, OptionalExtension};
use serde_json::{Value, json};
use std::{path::Path, sync::Arc};
use usage_query::{Query, Selection};

const CAPABILITY: &str = "private-companion-v1";

fn status(db: &Connection) -> Result<Value> {
    let capture = db
        .query_row(
            "select completed_at,outcome from capture_runs
        where completed_at is not null order by run_id desc limit 1",
            [],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?;
    let (at, outcome) = capture.unwrap_or_else(|| (String::new(), "never".into()));
    let outcome = match outcome.as_str() {
        v @ ("success" | "failed" | "interrupted" | "never") => v,
        _ => "unknown",
    };
    let coverage=scalar_fields(&usage_account::coverage(db)?,"complete fraction total_sources
        captured_sources stale_sources pending_files pending_bytes total_bytes captured_bytes history_gap_sources");
    let images = usage_account::images(db)?;
    let mut backfill = scalar_fields(
        &images,
        "complete artifacts_total tasks_total tasks_completed tasks_unavailable pending_tasks",
    );
    backfill["status"] = images["status"]
        .as_str()
        .filter(|v| matches!(*v, "complete" | "pending" | "partial"))
        .unwrap_or("partial")
        .into();
    Ok(
        json!({"ledger_revision":usage_ledger::revision(db)?,"last_capture_at":stamp(&at.into()),
        "last_capture_outcome":outcome,"coverage":coverage,"image_backfill":backfill}),
    )
}

pub fn health(home: &Path) -> Result<Value> {
    let db = usage_ledger::open_reader(&home.join(".codex-usage/usage-ledger.sqlite3"))?;
    let tx = db.unchecked_transaction()?;
    let mut data = status(&tx)?;
    data["capture_running"] = tx
        .query_row(
            "select exists(select 1 from capture_runs
        where completed_at is null and outcome='running')",
            [],
            |r| r.get::<_, bool>(0),
        )?
        .into();
    data["next_capture_seconds"] = Value::Null;
    data["capabilities"] = json!([CAPABILITY]);
    Ok(json!({"schema_version":1,"capability":CAPABILITY,"data":data}))
}

struct Scope {
    selection: Selection,
    request: Value,
}

fn scope(
    home: &Path,
    handles: &Handles,
    v: &Value,
    settings: &Value,
    now: DateTime<Utc>,
) -> Result<Scope> {
    fields(v, &["period", "project_ids", "start_date", "end_date"])?;
    let mut q = Query::new();
    if v.get("period").is_some() {
        q.insert("range".into(), vec![string(v, "period")?.into()]);
    }
    for name in ["start_date", "end_date"] {
        if !v[name].is_null() {
            q.insert(name.into(), vec![string(v, name)?.into()]);
        }
    }
    let mut ids = ids(v)?;
    ids.sort_unstable();
    ids.dedup();
    let mut selection = Selection::parse(&q, settings, now).map_err(|_| invalid())?;
    selection.projects = handles.projects(home, &ids)?;
    let request = json!({"period":selection.kind,"start_date":v["start_date"],"end_date":v["end_date"],"project_ids":ids});
    Ok(Scope { selection, request })
}

struct Read<'a> {
    home: &'a Path,
    handles: &'a Handles,
    db: &'a Connection,
    base: Value,
    file: Value,
}

impl Read<'_> {
    fn envelope(&self, scope: Value) -> Value {
        let mut envelope = self.base.clone();
        envelope["scope"] = scope;
        envelope
    }

    fn usage(&self, store: &mut Store, scope: Scope) -> Result<Arc<Observation>> {
        let s = &scope.selection;
        let mut envelope = self.envelope(scope.request);
        envelope["resolved_range"] = json!({"start_date":s.start,"end_date":s.end});
        let key = json!([
            self.file,
            usage_account::pricing_revision(),
            self.base["status"],
            self.base["timezone"],
            s.transitions,
            envelope["scope"],
            s.start_us,
            s.end_us
        ]);
        if let Some(hit) = store.cached(self.home, &key) {
            return Ok(hit);
        }
        let data = Arc::new(projection::materialize(
            self.db,
            self.home,
            self.handles,
            s,
            envelope,
        )?);
        store.insert(self.home, Some(key), data.clone())?;
        Ok(data)
    }
}

fn file_identity(path: &Path) -> Result<Value> {
    let meta = path.metadata()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(json!([meta.dev(), meta.ino(), meta.created().ok()]))
    }
    #[cfg(not(unix))]
    {
        Ok(json!([meta.created()?, meta.modified()?, meta.len()]))
    }
}

pub fn query(
    home: &Path,
    settings: &Value,
    body: &Value,
    kind: &str,
    handles: &Handles,
    store: &mut Store,
    now: DateTime<Utc>,
) -> Result<Value> {
    if body.get("cursor").is_some() {
        fields(body, &["kind", "cursor"])?;
        return store.next(home, kind, string(body, "cursor")?);
    }
    match kind {
        "projects" => fields(body, &["kind", "limit"])?,
        "allowance" => fields(body, &["kind"])?,
        "compare" => fields(body, &["kind", "left", "right"])?,
        "summary" => fields(body, &["kind", "scope"])?,
        "breakdown" => fields(body, &["kind", "scope", "dimension", "metric", "limit"])?,
        _ => return Err(invalid()),
    }
    let size = limit(body)?;
    let dimension = match body.get("dimension") {
        Some(v) => DIMENSIONS
            .into_iter()
            .find(|d| v == d)
            .ok_or_else(invalid)?,
        None => "project",
    };
    let metric = match body.get("metric") {
        Some(v) => v
            .as_str()
            .filter(|m| matches!(*m, "tokens" | "api_cost"))
            .ok_or_else(invalid)?,
        None => "api_cost",
    };
    let parse = |v: &Value| scope(home, handles, v, settings, now);
    let left = match kind {
        "compare" => parse(&body["left"])?,
        _ => parse(body.get("scope").unwrap_or(&json!({})))?,
    };
    let right = (kind == "compare")
        .then(|| parse(&body["right"]))
        .transpose()?;
    let path = home.join(".codex-usage/usage-ledger.sqlite3");
    let identity = file_identity(&path)?;
    let db = usage_ledger::open_reader(&path)?;
    let tx = db.unchecked_transaction()?;
    let status = status(&tx)?;
    // Don't attach a snapshot opened before a replacement to its successor.
    anyhow::ensure!(identity == file_identity(&path)?, "ledger replaced");
    let read = Read {
        home,
        handles,
        db: &tx,
        file: identity,
        base: json!({
            "schema_version":1,"generated_at":now.to_rfc3339_opts(SecondsFormat::Micros,false),
            "timezone":left.selection.timezone.to_string(),"status":status,"pricing_revision":usage_account::pricing_revision(),
            "price_basis":"effective-dated API equivalent; estimated Standard credits; images separate"
        }),
    };
    if kind == "projects" {
        let obs = Observation::page(
            read.envelope(json!({"period":"catalog"})),
            projection::projects(&tx, home, handles)?,
        );
        return store.first(home, obs, "projects", "project", size);
    }
    if kind == "allowance" {
        let mut result = read.envelope(json!({"period":"account-wide"}));
        result["data"] = allowance(&tx, &status, now)?;
        return Ok(result);
    }
    let a = read.usage(store, left)?;
    if let Some(right) = right {
        let b = read.usage(store, right)?;
        let pair = |name: &str| json!({"left":a.envelope[name],"right":b.envelope[name]});
        let mut result = read.envelope(pair("scope"));
        result["resolved_range"] = pair("resolved_range");
        result["data"] = projection::compare(&a.summary, &b.summary);
        return Ok(result);
    }
    if kind == "summary" {
        return Ok(a.result());
    }
    let obs = Observation::page(a.envelope.clone(), a.rows.sorted(dimension, metric));
    store.first(home, obs, "breakdown", dimension, size)
}
