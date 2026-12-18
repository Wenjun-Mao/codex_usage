//! Persist compact proofs of links actually sent to the user, separately from
//! report materialization. A fresh process must reject invented or stale state
//! just as a process with a warm report does.
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Duration, Utc};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;
use usage_agent::ApiError;
use usage_query::{Query, Selection, first};
use usage_view::digest;

const VERSION: &str = "native-report-2";
const MAX_SCOPES: i64 = 256;
const TTL: Duration = Duration::hours(24);
const MAX_RECEIPT: i64 = 16 * 1024 * 1024;

pub struct Identity {
    pub file: String,
    pub revision: i64,
    pub token: Value,
    pub account: String,
    pub selected: String,
    pub chart: String,
}

impl Identity {
    pub fn new(db: &Connection, status: &Value, s: &Selection) -> Result<Self> {
        let revision = status["ledger_revision"]
            .as_i64()
            .context("missing revision")?;
        let file = usage_ledger::file_identity(db)?;
        let token = usage_account::dependency(db)?;
        let allowance = &status["plan_allowance"];
        let elapsed = allowance["active_buckets"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|b| {
                b["duration_minutes"] == 10080
                    && b["resets_at"]
                        .as_i64()
                        .is_some_and(|v| v <= s.now.timestamp())
            });
        let account = digest(&json!([
            VERSION,
            usage_account::pricing_revision(),
            file,
            db.path(),
            token,
            revision,
            status["coverage"],
            allowance["active_buckets"],
            allowance["probe_status"],
            elapsed,
            s.timezone.name(),
            s.transitions
        ]));
        let future = allowance["active_buckets"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|p| p["duration_minutes"] == 10080)
            .filter_map(|p| p["timestamp"].as_str()?.parse::<DateTime<Utc>>().ok())
            .any(|at| at > s.now);
        let chart = digest(&json!([
            account,
            s.today,
            s.kind,
            s.start_us,
            s.end_us,
            s.projects,
            s.image_projects(),
            future
        ]));
        let selected = digest(&json!([chart, s.theme]));
        Ok(Self {
            file,
            revision,
            token,
            account,
            selected,
            chart,
        })
    }

    fn scope(&self, kind: Kind) -> &str {
        match kind {
            Kind::BreakDown => &self.chart,
            Kind::Allowance => &self.selected,
        }
    }

    pub fn current(&self, db: &Connection) -> Result<bool> {
        Ok(self.file == usage_ledger::file_identity(db)?
            && self.revision == usage_ledger::revision(db)?
            && self.token == usage_account::dependency(db)?)
    }
}

#[derive(Clone, Copy)]
pub enum Kind {
    BreakDown,
    Allowance,
}
impl Kind {
    fn prefix(self) -> &'static str {
        match self {
            Self::BreakDown => "native-breakdown-issued:",
            Self::Allowance => "native-allowance-issued:",
        }
    }
    fn param(self) -> &'static str {
        match self {
            Self::BreakDown => "breakdown_action",
            Self::Allowance => "allowance_action",
        }
    }
    fn expired(self) -> ApiError {
        match self {
            Self::BreakDown => ApiError::conflict(
                "breakdown_scope_expired",
                "Issued breakdown scope expired; reload without chart commands",
            ),
            Self::Allowance => ApiError::conflict(
                "allowance_scope_expired",
                "Issued allowance history scope expired; reload without history commands",
            ),
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Receipt {
    account: String,
    selected: String,
    hashes: Vec<String>,
}

fn invalid() -> ApiError {
    ApiError::bad_request("Invalid or unissued report command")
}

pub fn state(
    db: &Connection,
    kind: Kind,
    query: &Query,
    id: &Identity,
    mode: &str,
) -> Result<Option<Value>> {
    let Some(raw) = first(query, kind.param()) else {
        return Ok(None);
    };
    if raw.len() > 131072 || query[kind.param()].len() != 1 {
        return Err(invalid().into());
    }
    let mut action: Value = serde_json::from_str(raw).map_err(|_| invalid())?;
    let scope = action["scope"].as_str().ok_or_else(invalid)?;
    if !action["state"].is_object()
        || action.as_object().is_none_or(|o| o.len() != 2)
        || scope.len() != 64
        || !scope
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    {
        return Err(invalid().into());
    }
    let key = format!("{}{scope}", kind.prefix());
    let (stamp, receipt): (String, String) = db
        .query_row(
            "select created_at,html from rendered_reports
        where cache_key=? and pricing_revision=? and length(cast(html as blob))<=?",
            params![key, VERSION, MAX_RECEIPT],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .ok_or_else(invalid)?;
    let receipt: Receipt = serde_json::from_str(&receipt).map_err(|_| invalid())?;
    let issued: DateTime<Utc> = stamp.parse().map_err(|_| invalid())?;
    let now = Utc::now();
    if issued < now - TTL
        || issued > now + Duration::minutes(2)
        || !receipt.hashes.contains(&digest(&action))
    {
        return Err(invalid().into());
    }
    let follow_selection = matches!(kind, Kind::Allowance) && mode == "requested";
    if receipt.account != id.account || (!follow_selection && receipt.selected != id.scope(kind)) {
        return Err(kind.expired().into());
    }
    Ok(Some(action["state"].take()))
}

pub struct Publication {
    kind: Kind,
    key: String,
    value: String,
}
impl Publication {
    pub fn prepare(kind: Kind, nav: &Value, id: &Identity) -> Result<Self> {
        let scope = nav["scope"].as_str().context("expected action scope")?;
        let actions = nav["actions"]
            .as_array()
            .context("expected navigation actions")?;
        ensure!(
            actions.iter().all(|a| a["scope"] == scope),
            "mismatched navigation scope"
        );
        let value = serde_json::to_string(&Receipt {
            account: id.account.clone(),
            selected: id.scope(kind).to_owned(),
            hashes: actions.iter().map(digest).collect(),
        })?;
        ensure!(
            value.len() <= MAX_RECEIPT as usize,
            "too many issued actions"
        );
        Ok(Self {
            kind,
            key: format!("{}{scope}", kind.prefix()),
            value,
        })
    }

    fn save(&self, db: &Connection, id: &Identity, now: DateTime<Utc>) -> Result<()> {
        let pattern = format!("{}*", self.kind.prefix());
        db.execute("insert into rendered_reports(cache_key,ledger_revision,pricing_revision,created_at,html)
            values (?,?,?,?,?) on conflict(cache_key) do update set ledger_revision=excluded.ledger_revision,
            pricing_revision=excluded.pricing_revision, created_at=excluded.created_at,html=excluded.html",
            params![self.key,id.revision,VERSION,now.to_rfc3339(),self.value])?;
        db.execute(
            "delete from rendered_reports where cache_key glob ? and created_at<?",
            params![pattern, (now - TTL).to_rfc3339()],
        )?;
        db.execute(
            "delete from rendered_reports where cache_key in(select cache_key from rendered_reports
            where cache_key glob ? order by created_at desc, cache_key desc limit -1 offset ?)",
            params![pattern, MAX_SCOPES],
        )?;
        Ok(())
    }
}

/// Never hold the snapshot while waiting for a competing writer. Do not
/// attach an old issuance to a different database or a different generation.
pub fn publish(path: &Path, id: &Identity, writes: &[Publication]) -> Result<()> {
    publish_with_report(path, id, writes, None)
}

pub(super) fn publish_with_report(
    path: &Path,
    id: &Identity,
    writes: &[Publication],
    attachment: Option<&super::Attachment>,
) -> Result<()> {
    let mut db = usage_ledger::open_writer(path)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if !id.current(&tx)? {
        return Err(ApiError::conflict(
            "report_scope_expired",
            "Ledger changed; refresh the report",
        )
        .into());
    }
    let now = Utc::now();
    for item in writes {
        item.save(&tx, id, now)?;
    }
    match attachment {
        Some(super::Attachment::Web(entry)) => entry.save(&tx, id)?,
        Some(super::Attachment::Diagnostics(projection)) => projection.save(&tx)?,
        None => {}
    }
    tx.commit()?;
    Ok(())
}
