//! A compatible older writer can advance the language checkpoint without
//! inspecting Sound calls. Keep the covered boundaries independent of it.
use crate::{checkpoint::Saved, inventory::Guards};
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension};
use std::collections::BTreeMap;

const KEY: &str = "native-sound-covered-v1";
// Modification time nominates a source. It never proves consumption.
pub(super) const LAUNCH_NS: i64 = 1_797_984_000_000_000_000;

pub(super) struct Covered(BTreeMap<i64, Guards>);

impl Covered {
    pub fn load(db: &Connection) -> Result<Option<Self>> {
        let raw = db
            .query_row("SELECT value FROM schema_meta WHERE key=?", [KEY], |r| {
                r.get::<_, String>(0)
            })
            .optional()?;
        Ok(raw.and_then(|v| serde_json::from_str(&v).ok()).map(Self))
    }

    pub fn includes(&self, p: &Saved) -> bool {
        p.generation.and_then(|id| self.0.get(&id)) == Some(&p.guards)
    }

    // Record the committed boundaries, including same-pass appends, not the
    // initial inventory. A pending reverse scan has its own resumable cursor.
    pub fn record(db: &Connection) -> Result<()> {
        let current = db
            .prepare_cached(
                "SELECT g.generation_id,g.captured_size,g.head_sha256,g.boundary_sha256
             FROM ledger_generations g JOIN ledger_sources s USING(source_id)
             JOIN files f ON f.file_key=s.source_key
             WHERE f.mtime_ns>=? AND g.status='trusted' AND g.captured_size>0",
            )?
            .query_map([LAUNCH_NS], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    Guards {
                        offset: r.get::<_, i64>(1)? as u64, // captured_size > 0 above
                        head: r.get(2)?,
                        tail: r.get(3)?,
                    },
                ))
            })?
            .collect::<rusqlite::Result<BTreeMap<_, _>>>()?;
        Self(current).save(db)
    }

    fn save(&self, db: &Connection) -> Result<()> {
        db.execute(
            "INSERT INTO schema_meta VALUES(?,?) ON CONFLICT(key) DO UPDATE SET
             value=excluded.value WHERE value!=excluded.value",
            (KEY, serde_json::to_string(&self.0)?),
        )?;
        Ok(())
    }
}

// Archive installation runs after live capture in its own transaction.
// Certify only the generation that this replay actually parsed.
pub(crate) fn mark_replay(db: &Connection, previous: Option<i64>, generation: i64) -> Result<()> {
    let Some(mut covered) = Covered::load(db)? else {
        return Ok(());
    };
    if let Some(id) = previous {
        covered.0.remove(&id);
    }
    let (size, head, tail): (i64, String, String) = db.query_row(
        "SELECT captured_size,head_sha256,boundary_sha256 FROM ledger_generations
         WHERE generation_id=? AND status='trusted'",
        [generation],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    covered.0.insert(
        generation,
        Guards {
            offset: size.try_into()?,
            head,
            tail,
        },
    );
    covered.save(db)
}
