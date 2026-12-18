use crate::{
    checkpoint::Catalog,
    history::History,
    inventory::Source,
    inventory::{Stamp, WINDOW, sha},
    plan::Group,
    reader::{Reader, Row},
    state::Metadata,
};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension};
use std::collections::{BTreeMap, HashMap};

pub const EXTRA: u64 = 8 << 20;
pub const DEFER: &str = "paginated_history_budget_deferred";
pub const OVERSIZE: &str = "paginated_history_row_exceeds_capture_quantum";
pub const TOO_LARGE: &str = "paginated_history_proof_exceeds_batch";

/// Relevant JSON rows must fit in one quantum. Bodies known to be irrelevant
/// can be drained across multiple calls.
#[derive(Clone, Copy, Debug)]
pub struct CaptureLimits {
    pub file_bytes: u64,
    pub batch_bytes: u64,
}
impl Default for CaptureLimits {
    fn default() -> Self {
        Self {
            file_bytes: crate::reader::MAX_ROW,
            batch_bytes: 64 << 20,
        }
    }
}

/// Only a scheduler hint. Never substitutes for a checkpoint or guard.
pub fn header(h: &mut History<'_>, index: usize, db: &Connection) -> Result<Option<String>> {
    let source = &h.inventory.files[index];
    // v1 may contain a stem inferred after a decoder limit, or a cached
    // rejection at the old 64 KiB probe boundary. Neither is authoritative.
    let name = format!("native-header-v2:{}", sha(source.name()));
    if let Some(raw) = db
        .prepare_cached("select value from schema_meta where key=?")?
        .query_row([&name], |r| r.get::<_, String>(0))
        .optional()?
        && let Ok((stamp, key)) =
            serde_json::from_str::<(Stamp, Result<Option<String>, String>)>(&raw)
        && stamp == source.stamp
    {
        return key.map_err(anyhow::Error::msg);
    }
    // Admit fast probes in the first half of the shared budget. A long
    // header can borrow the remainder; completed discoveries are cached so
    // the next batch can start with the first deferred file or proof.
    ensure!(h.extra + WINDOW.min(source.stamp.size) <= EXTRA / 2, DEFER);
    h.pins.insert(index);
    let before = h.bytes;
    let key = discover(source, &mut h.bytes, EXTRA - h.extra);
    h.extra += h.bytes - before;
    if !key
        .as_ref()
        .is_err_and(|e| e.is::<std::io::Error>() || e.to_string() == DEFER)
    {
        h.headers += 1;
        let outcome = key.as_ref().map_err(crate::plan::reason);
        db.prepare_cached("insert or replace into schema_meta values(?,?)")?
            .execute((name, serde_json::to_string(&(source.stamp, outcome))?))?;
    }
    key
}

fn discover(s: &Source, bytes: &mut u64, limit: u64) -> Result<Option<String>> {
    // The small read-ahead remains the fast path. Continue on the same
    // pinned descriptor instead of reopening and paying for the prefix twice.
    let mut reader = Reader::header(s, limit)?;
    let mut activity = false;
    loop {
        match reader.next(bytes, false, false)? {
            Row::Pending | Row::Drain => {
                if reader.end() != s.stamp.size {
                    ensure!(limit == EXTRA, DEFER);
                    anyhow::bail!("paginated_history_header_budget_exhausted");
                }
                if !activity {
                    return Ok(None);
                }
                ensure!(
                    s.id.as_ref().is_none_or(|id| id.logical == id.physical),
                    "paginated_history_header_mismatch"
                );
                return Ok(Some(s.stem().into()));
            }
            Row::Json(row) if row["type"] == "session_meta" => {
                let m = Metadata::parse(&row, s)?;
                return Ok(Some(m.identity(s.id.as_ref())?.0));
            }
            Row::Json(_) => activity = true,
            _ => {}
        }
    }
}

pub fn guard_bytes(n: u64) -> u64 {
    if n <= WINDOW { n } else { WINDOW * 2 }
}

pub struct Schedule {
    attempts: HashMap<String, i64>,
    next: i64,
}
impl Schedule {
    pub fn untried(&self, key: &str) -> bool {
        !self.attempts.contains_key(key)
    }
    pub fn load(db: &Connection) -> Result<Self> {
        let mut q = db.prepare(
            "select substr(key,length('native-attempt:')+1),cast(value as integer)
          from schema_meta where key glob 'native-attempt:*'",
        )?;
        let attempts = q
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<HashMap<String, i64>>>()?;
        let next = attempts
            .values()
            .copied()
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        Ok(Self { attempts, next })
    }
    pub fn order<'a>(
        &self,
        groups: &'a BTreeMap<String, Group>,
        old: &Catalog,
        preferred: &[String],
    ) -> Vec<&'a String> {
        let mut order: Vec<_> = groups.keys().collect();
        order.sort_by_key(|&k| {
            let g = &groups[k];
            let p = old.get(k);
            let size = g.members.iter().map(|(_, s)| s.size).max().unwrap_or(0);
            let growth = p.is_some_and(|v| v.valid && v.size < size);
            let age = p.map(|v| v.parsed_at.as_str()).unwrap_or("");
            let failed =
                p.is_some_and(|v| !v.error.is_empty() && v.error != crate::stage::PROGRESS);
            (
                failed,
                !g.members.iter().any(|(s, _)| preferred.contains(s)),
                !growth,
                self.attempts.get(k).copied().unwrap_or(0),
                age,
                size.saturating_sub(p.map_or(0, |v| v.guards.offset)),
            )
        });
        order
    }
    pub fn attempted(&self, db: &Connection, key: &str) -> Result<()> {
        db.prepare_cached("insert or replace into schema_meta values(?,?)")?
            .execute((format!("native-attempt:{key}"), self.next.to_string()))?;
        Ok(())
    }
    pub fn clear(&self, db: &Connection, key: &str) -> Result<()> {
        if self.attempts.contains_key(key) {
            db.prepare_cached("delete from schema_meta where key=?")?
                .execute([format!("native-attempt:{key}")])?;
        }
        Ok(())
    }
}
