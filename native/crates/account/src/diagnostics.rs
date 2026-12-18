//! Support evidence is a disposable summary, never a report or a fit cache.
//! Prepare on the rendering snapshot; publish with the dashboard's receipts.
use crate::{Account, PRICING_AS_OF, RATES};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, sync::LazyLock};

pub const MAX_BYTES: usize = 48 * 1024;
pub const MAX_PACES: usize = 24;
const VERSION: u32 = 1;
const PREFIX: &str = "native-allowance-support:";
static KEY: LazyLock<String> = LazyLock::new(|| {
    format!(
        "{PREFIX}v{VERSION}:{PRICING_AS_OF}:{:x}",
        Sha256::digest(RATES)
    )
});

const PACE: &str = "name limit_id duration_minutes anchor reset method reason boundary span_seconds
    horizon_seconds observations movement rate gap_seconds corrections conflicts cost observed_start
    coverage_complete unpriced_tokens calibrated_reason exhaustion reset_balance expires_at";
const ESTIMATE: &str = "confidence value span bins cost_span r_squared sensitivity_ratio";
const REFERENCE: &str = "value previous start end available_at confidence";

pub fn scalars(source: &Value, fields: &str) -> Value {
    let mut out = json!({});
    for key in fields.split_ascii_whitespace() {
        match &source[key] {
            Value::String(s) => out[key] = s.chars().take(96).collect::<String>().into(),
            Value::Object(_) | Value::Array(_) => (),
            v => out[key] = v.clone(),
        }
    }
    out
}

pub fn estimate(source: &Value) -> Value {
    scalars(source, ESTIMATE)
}

pub fn pace(source: &Value) -> Value {
    let mut out = scalars(source, PACE);
    if source["reference"].is_object() {
        out["reference"] = scalars(&source["reference"], REFERENCE);
    }
    out
}

// One count per distinct raw capture, not per storage row, expanded origin,
// calibrated point or visible page. Never materialize the directory here.
#[derive(serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Evidence {
    window_count: usize,
    capture_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    headline_estimate: Option<Value>,
    paces: Vec<Value>,
    omitted_paces: usize,
}

impl Evidence {
    fn from_report(report: &Value, captures: usize) -> Result<Self> {
        let mut paces = Vec::new();
        let mut total = 0;
        for series in report["paces"].as_array().context("missing pace series")? {
            let rows = series.as_array().context("invalid pace series")?;
            total += rows.len();
            paces.extend(rows.iter().take(MAX_PACES - paces.len()).map(pace));
        }
        Ok(Self {
            window_count: report["windows"]
                .as_array()
                .context("missing windows")?
                .len(),
            capture_count: captures,
            headline_estimate: report["headline"]["estimate"]
                .as_object()
                .map(|_| estimate(&report["headline"]["estimate"])),
            omitted_paces: total - paces.len(),
            paces,
        })
    }

    fn verified(self) -> Option<Value> {
        if self.capture_count == 0
            || self.paces.len() > MAX_PACES
            || self.paces.iter().any(|p| !p.is_object() || pace(p) != *p)
            || self
                .headline_estimate
                .as_ref()
                .is_some_and(|v| !v.is_object() || estimate(v) != *v)
        {
            return None;
        }
        let mut value = serde_json::to_value(self).ok()?;
        value["state"] = "cached".into();
        Some(value)
    }
}

#[derive(serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    version: u32,
    digest: String,
    evidence: Evidence,
}

fn digest(revision: i64, complete: bool, token: &Value, evidence: &Evidence) -> Result<String> {
    // Bind all authority, not just row metadata. A copied/retagged row cannot
    // become current, and an old payload with edited aggregates is a miss.
    let bytes = serde_json::to_vec(&(KEY.as_str(), revision, complete, token, evidence))?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

// Check the exact tracking contract on the pinned connection. A dropped or
// replaced trigger can otherwise leave a matching generation after a mutation.
fn tracked(db: &Connection) -> Result<Option<Value>> {
    static EXPECTED: LazyLock<BTreeMap<String, String>> = LazyLock::new(|| {
        serde_json::from_str(include_str!("../data/tracking.json"))
            .expect("embedded tracking schema")
    });
    let mut stmt = db.prepare("select name,sql from main.sqlite_schema where
        (type='table' and name in ('dashboard_preparation_state','dashboard_preparation_quota_changes'))
        or (type='trigger' and (name glob 'dashboard_preparation_*' or name glob 'quota_replacement_guard_*'))")?;
    let mut rows = stmt.query([])?;
    let mut seen = 0;
    while let Some(r) = rows.next()? {
        let name = r.get_ref(0)?.as_str()?;
        let sql = r.get_ref(1)?.as_str()?;
        if EXPECTED.get(name).map(String::as_str) != Some(sql) {
            return Ok(None);
        }
        seen += 1;
    }
    if seen != EXPECTED.len() {
        return Ok(None);
    }
    // A damaged tracking row is a cold cache, not a failed diagnostic copy.
    let token = db
        .query_row(
            "select epoch,generation,quota_generation
        from main.dashboard_preparation_state where typeof(epoch)='text'
          and octet_length(epoch) between 1 and 128
          and typeof(generation)='integer' and typeof(quota_generation)='integer'
          and (select count(*) from main.dashboard_preparation_state)=1",
            [],
            |row| {
                Ok(json!([
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?
                ]))
            },
        )
        .optional()?;
    Ok(token.filter(valid_token))
}

fn valid_token(token: &Value) -> bool {
    token[0]
        .as_str()
        .is_some_and(|epoch| !epoch.is_empty() && epoch.len() <= 128)
        && matches!((token[1].as_i64(),token[2].as_i64()),(Some(g),Some(q)) if g>=q && q>=0)
}

pub struct Projection {
    revision: i64,
    complete: bool,
    token: Value,
    payload: String,
}

impl Projection {
    /// Call after successful history generation within Engine::visit. Empty
    /// history, missing tracking and deferred-only work do not issue evidence.
    pub fn prepare(account: &Account<'_>) -> Result<Option<Self>> {
        if account.current.directory.is_none() || account.raw.distinct.is_empty() {
            return Ok(None);
        }
        let key = &account.current.key;
        let revision = key[0].as_i64().context("missing report revision")?;
        let token = &key[1];
        let complete = account.complete;
        if !valid_token(token) || key[2] != complete {
            return Ok(None);
        }
        let mut envelope = Envelope {
            version: VERSION,
            digest: String::new(),
            evidence: Evidence::from_report(account.report(), account.raw.distinct.len())?,
        };
        loop {
            envelope.digest = digest(revision, complete, token, &envelope.evidence)?;
            let payload = serde_json::to_string(&envelope)?;
            if payload.len() <= MAX_BYTES {
                return Ok(Some(Self {
                    revision,
                    complete,
                    token: token.clone(),
                    payload,
                }));
            }
            if envelope.evidence.paces.pop().is_none() {
                return Ok(None);
            }
            envelope.evidence.omitted_paces += 1;
        }
    }

    /// Inside the caller's already fenced writer transaction. Never advance
    /// revision, consume dirty spans or overwrite the Python report namespace.
    pub fn save(&self, db: &Connection) -> Result<()> {
        ensure!(
            !db.is_autocommit(),
            "support publication requires a transaction"
        );
        let current: bool = db.query_row(
            "select exists(select 1 from main.ledger_meta
            where key='ledger_revision' and value=?)",
            [self.revision.to_string()],
            |r| r.get(0),
        )?;
        ensure!(
            current
                && tracked(db)?.as_ref() == Some(&self.token)
                && crate::coverage(db)?["complete"] == self.complete,
            "allowance support snapshot changed"
        );
        let args = params![self.revision, KEY.as_str(), self.complete, self.payload];
        db.execute(
            "delete from main.allowance_report_cache where pricing_revision glob ?1
            and not (ledger_revision=?2 and pricing_revision=?3 and coverage_complete=?4)",
            params![
                format!("{PREFIX}*"),
                self.revision,
                KEY.as_str(),
                self.complete
            ],
        )?;
        db.execute(
            "insert into main.allowance_report_cache
            (ledger_revision,pricing_revision,coverage_complete,report_json) values(?,?,?,?)
            on conflict(ledger_revision,pricing_revision,coverage_complete) do update
            set report_json=excluded.report_json where report_json is not excluded.report_json",
            args,
        )?;
        Ok(())
    }
}

pub enum Lookup {
    Absent,
    Invalid,
    Cached(Value),
}

/// A native receipt that lost authority must not let a surviving Python row
/// without a generation proof resurrect evidence from that same revision.
pub fn cached(db: &Connection, revision: i64, complete: bool) -> Result<Lookup> {
    ensure!(!db.is_autocommit(), "support lookup requires a snapshot");
    let mut stmt = db.prepare(
        "select case when pricing_revision=? and coverage_complete=?
        and typeof(report_json)='text' and octet_length(report_json)<=?
        then cast(report_json as blob) end from main.allowance_report_cache
        where ledger_revision=? and pricing_revision glob ? limit 2",
    )?;
    let mut rows = stmt.query(params![
        KEY.as_str(),
        complete,
        MAX_BYTES as i64,
        revision,
        format!("{PREFIX}*")
    ])?;
    let Some(row) = rows.next()? else {
        return Ok(Lookup::Absent);
    };
    let Some(payload) = row.get::<_, Option<Vec<u8>>>(0)? else {
        return Ok(Lookup::Invalid);
    };
    let Ok(envelope) = serde_json::from_slice::<Envelope>(&payload) else {
        return Ok(Lookup::Invalid);
    };
    if envelope.version != VERSION || rows.next()?.is_some() {
        return Ok(Lookup::Invalid);
    }
    let Some(token) = tracked(db)? else {
        return Ok(Lookup::Invalid);
    };
    if envelope.digest != digest(revision, complete, &token, &envelope.evidence)? {
        return Ok(Lookup::Invalid);
    }
    Ok(envelope
        .evidence
        .verified()
        .map_or(Lookup::Invalid, Lookup::Cached))
}
