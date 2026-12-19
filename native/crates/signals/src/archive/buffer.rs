use super::INVALID;
use crate::{settle, source::Source, timing::Evidence};
use anyhow::{Result, ensure};
use rusqlite::Connection;

const MAX: usize = 64 << 20;
const BATCH: usize = 512;

// Compact facts avoid retaining tens of thousands of JSON object trees
// throughout an archive replay. Only a bounded batch is ever decoded.
#[derive(Default)]
pub(super) struct Buffer {
    rows: Vec<String>,
    tools: Evidence,
    bytes: usize,
}

impl Buffer {
    pub fn push(&mut self, delta: Evidence) -> Result<()> {
        for fact in delta.facts {
            let row = serde_json::to_string(&fact)?;
            self.bytes += row.len() + size_of::<String>();
            self.rows.push(row);
        }
        self.bytes += delta.tools.len() * size_of::<(f64, f64)>();
        self.tools.tools.extend(delta.tools);
        for turn in delta.uncertain {
            if !self.tools.uncertain.contains(&turn) {
                self.bytes += turn.len() + size_of::<String>();
                self.tools.uncertain.insert(turn);
            }
        }
        ensure!(self.bytes <= MAX, "archive timing projection limit");
        Ok(())
    }

    fn decode(batch: &[String]) -> Result<Evidence> {
        Ok(Evidence {
            facts: batch
                .iter()
                .map(|s| serde_json::from_str(s))
                .collect::<serde_json::Result<_>>()?,
            ..Evidence::default()
        })
    }

    pub fn check(&self, db: &Connection, s: &Source) -> Result<()> {
        ensure!(i64::try_from(self.rows.len())? == s.records, INVALID);
        for (i, batch) in self.rows.chunks(BATCH).enumerate() {
            ensure!(
                settle::aligned(
                    db,
                    s.generation,
                    i64::try_from(i * BATCH)?,
                    &Self::decode(batch)?
                )?,
                INVALID
            );
        }
        Ok(())
    }

    pub fn cache(self, db: &Connection, key: &str) -> Result<()> {
        settle::cache(db, key, &self.tools)?;
        for batch in self.rows.chunks(BATCH) {
            settle::cache(db, key, &Self::decode(batch)?)?;
        }
        Ok(())
    }
}
