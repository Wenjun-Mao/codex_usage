//! Only the short-lived web worker uses this cache. The database remains the
//! authority for freshness and all issued actions. Never reuse a previous page
//! for a new action, an old file handle or a different ledger generation.
use super::receipts::Identity;
use anyhow::Result;
use chrono::{DateTime, SecondsFormat, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use usage_query::Query;
use usage_view::digest;

const NS: &str = "native-prepared:";
const VERSION: &str = "html5";
const ROWS: i64 = 6;
const BYTES: usize = 4 * 1024 * 1024;
const MAX_AGE: i64 = 300_000_000;

pub struct Slot {
    key: String,
    at: DateTime<Utc>,
}

pub struct Entry {
    key: String,
    when: String,
    proof: String,
    content: String,
}

fn seal(key: &str, when: &str, until: i64, content: &str) -> String {
    let mut h = Sha256::new();
    h.update(format!("{VERSION}:{key}:{when}:{until}:"));
    h.update(content);
    format!("{VERSION}:{until}:{:x}", h.finalize())
}

impl Slot {
    pub fn for_report(
        id: &Identity,
        query: &Query,
        status: &Value,
        now: DateTime<Utc>,
        project_group: Option<&Value>,
    ) -> Option<Self> {
        if query.keys().any(|k| k.ends_with("_action")) {
            return None;
        }
        let mut authority = status.clone();
        let plan = authority.get_mut("plan_allowance")?.as_object_mut()?;
        // The age counter isn't rendered. Status is freshly assembled even on a hit.
        plan.remove("probe_age_seconds");
        let mut phases = vec![];
        for b in plan.get("active_buckets")?.as_array()? {
            let observed = b["timestamp"].as_str()?.parse::<DateTime<Utc>>().ok()?;
            let age = now.timestamp() * 1_000_000 - observed.timestamp_micros();
            phases.push((
                age < 0,
                age > 3_600_000_000_i64,
                b["resets_at"]
                    .as_i64()
                    .is_some_and(|t| t <= now.timestamp()),
            ));
        }
        let hash = digest(&json!([
            VERSION,
            usage_metrics::AUDIO_PRICING_REVISION,
            id.selected,
            query,
            project_group,
            authority,
            phases
        ]));
        Some(Self {
            key: format!("{NS}{hash}"),
            at: now,
        })
    }

    pub fn read(&self, db: &Connection, id: &Identity) -> Result<Option<Value>> {
        let found = db
            .query_row(
                "select created_at,pricing_revision,html from rendered_reports
             where cache_key=? and ledger_revision=? and length(cast(html as blob))<=?
             and typeof(html)='text' and length(pricing_revision)<128 and length(created_at)<128",
                params![self.key, id.revision, BYTES as i64],
                |r| {
                    Ok((
                        r.get::<_, String>(0).ok(),
                        r.get::<_, String>(1).ok(),
                        r.get::<_, String>(2).ok(),
                    ))
                },
            )
            .optional()?;
        let Some((Some(when), Some(proof), Some(content))) = found else {
            return Ok(None);
        };
        let Some(birth) = when
            .parse::<DateTime<Utc>>()
            .ok()
            .map(|x| x.timestamp_micros())
        else {
            return Ok(None);
        };
        let Some(until) = proof.split(':').nth(1).and_then(|s| s.parse::<i64>().ok()) else {
            return Ok(None);
        };
        let now = self.at.timestamp_micros();
        if !(birth <= now && now < until && until <= birth.saturating_add(MAX_AGE))
            || proof != seal(&self.key, &when, until, &content)
        {
            return Ok(None);
        }
        let Ok(mut response) = serde_json::from_str::<Value>(&content) else {
            return Ok(None);
        };
        if response["ledger_revision"] != id.revision
            || !response["html"].is_string()
            || response["allowance_navigation"]["deferred"] != true
        {
            return Ok(None);
        }
        response["cache_hit"] = json!(true);
        Ok(Some(response))
    }

    pub fn encode(&self, response: &Value, deadline: f64) -> Option<Entry> {
        if !deadline.is_finite() || response["html"].as_str()?.len() > BYTES {
            return None;
        }
        let start = self.at.timestamp_micros();
        let until = ((deadline * 1e6).floor() as i64).min(start.checked_add(MAX_AGE)?);
        if until <= start {
            return None;
        }
        let content = serde_json::to_string(response).ok()?;
        if content.len() > BYTES {
            return None;
        }
        let when = self.at.to_rfc3339_opts(SecondsFormat::Micros, true);
        let proof = seal(&self.key, &when, until, &content);
        Some(Entry {
            key: self.key.clone(),
            when,
            proof,
            content,
        })
    }
}

impl Entry {
    pub fn save(&self, db: &Connection, id: &Identity) -> Result<()> {
        db.execute(
            "insert into rendered_reports(cache_key,ledger_revision,pricing_revision,created_at,html)
             values(?,?,?,?,?) on conflict(cache_key) do update set
             ledger_revision=excluded.ledger_revision,pricing_revision=excluded.pricing_revision,
             created_at=excluded.created_at,html=excluded.html",
            params![self.key,id.revision,self.proof,self.when,self.content])?;
        db.execute(
            "delete from rendered_reports where cache_key in (select cache_key from rendered_reports
             where cache_key glob ? order by created_at desc,cache_key desc limit -1 offset ?)",
            params![format!("{NS}*"),ROWS])?;
        Ok(())
    }
}
