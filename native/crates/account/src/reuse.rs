//! Optional one-snapshot reuse. Count every mutation, don't infer an append
//! from a later clock or a fresh ledger revision. A miss re-reads the ledger.
use crate::{db::Db, quota::Raw};
use anyhow::{Result, ensure};
use serde_json::Value;
use std::collections::BTreeMap;

const MAX_POINTS: usize = 800_000;
const MAX_CHANGES: i64 = 4096;

struct Mark {
    epoch: String,
    generation: i64,
    quota: i64,
    observations: i64,
    provenance: i64,
    last: i64,
    assoc: i64,
    stamp: String,
    schema: i64,
}

impl Mark {
    fn read(db: &Db) -> Result<Self> {
        let expected: BTreeMap<String, String> =
            serde_json::from_slice(include_bytes!("../data/tracking.json"))?;
        let mut actual = BTreeMap::new();
        db.each("select name,sql from sqlite_master where (type='table' and name in
            ('dashboard_preparation_state','dashboard_preparation_quota_changes')) or
            (type='trigger' and (name glob 'dashboard_preparation_*' or name glob 'quota_replacement_guard_*'))", |r|{
            actual.insert(r.text(0)?.to_owned(),r.text(1)?.to_owned());Ok(())
        })?;
        ensure!(actual == expected, "unverified triggers");
        let mut value = None;
        db.each(
            "select epoch,generation,quota_generation,
            (select count(*) from quota_observations),(select count(*) from quota_provenance),
            (select max(rowid) from quota_observations),(select max(rowid) from quota_provenance),
            (select max(timestamp) from quota_observations)
            from dashboard_preparation_state",
            |r| {
                ensure!(value.is_none(), "duplicate state");
                value = Some(Self {
                    epoch: r.text(0)?.into(),
                    generation: r.int(1)?,
                    quota: r.int(2)?,
                    observations: r.int(3)?,
                    provenance: r.int(4)?,
                    last: r.optional(5)?.unwrap_or(0),
                    assoc: r.optional(6)?.unwrap_or(0),
                    stamp: r.nullable_text(7)?.unwrap_or("").into(),
                    schema: db.number("pragma schema_version")?,
                });
                Ok(())
            },
        )?;
        let state = value.ok_or_else(|| anyhow::anyhow!("no preparation state"))?;
        ensure!(
            !state.epoch.is_empty() && state.generation >= state.quota && state.quota >= 0,
            "invalid state"
        );
        Ok(state)
    }

    fn delta(&self, db: &Db, new: &Self) -> Result<i64> {
        ensure!(
            self.schema == new.schema
                && self.epoch == new.epoch
                && self.generation <= new.generation,
            "identity"
        );
        let n = new.quota - self.quota;
        let a = new.observations - self.observations;
        let b = new.provenance - self.provenance;
        // A verified AFTER trigger increments the generation for every insertion,
        // update or deletion. Growth equal to that increment excludes updates,
        // removals and hidden REPLACE removals. All growth must be in new rowids.
        ensure!(
            (0..=MAX_CHANGES).contains(&n)
                && a >= 0
                && b >= 0
                && n == a + b
                && n <= new.generation - self.generation
                && new.last >= self.last
                && new.assoc >= self.assoc,
            "not pure growth"
        );
        if n == 0 {
            ensure!(
                new.last == self.last && new.assoc == self.assoc && self.stamp == new.stamp,
                "rollback"
            );
            return Ok(0);
        }
        ensure!(a > 0 && new.stamp >= self.stamp, "not append");
        let k = self.last;
        let h = self.assoc;
        ensure!(
            db.number(&format!(
                "select count(*) from dashboard_preparation_quota_changes where
                generation>{} and generation<={} and typeof(start) in ('real','integer')
                and start between -1e300 and 1e300",
                self.quota, new.quota
            ))? == n,
            "journal gap"
        );
        ensure!(
            db.number(&format!(
                "select count(*) from quota_observations where rowid>{k}"
            ))? == a,
            "rowid reuse"
        );
        let mut inspected = 0;
        db.each(
            &format!(
                "select timestamp,timestamps_blob is null from quota_observations where rowid>{k}"
            ),
            |r| {
                ensure!(
                    r.text(0)? >= self.stamp.as_str() && r.int(1)? == 1,
                    "out-of-order or compressed"
                );
                inspected += 1;
                Ok(())
            },
        )?;
        ensure!(
            inspected == a
                && db.number(&format!(
                    "select count(*) from quota_provenance p
            cross join quota_observations o using(observation_key)
            where p.rowid>{h} and o.rowid>{k}"
                ))? == b,
            "old provenance"
        );
        Ok(a)
    }
}

#[derive(Default)]
pub struct Memo {
    data: Option<Raw>,
    mark: Option<Mark>,
}

impl Memo {
    pub fn read(&mut self, db: &Db, incremental: bool, stats: &mut Value) -> Result<Raw> {
        let current = if incremental {
            Mark::read(db).ok()
        } else {
            None
        };
        let previous = self.mark.take();
        let mut raw = self.data.take();
        let mut kind = "full";
        if let (Some(old), Some(new), Some(prefix)) = (previous, current.as_ref(), raw.as_mut())
            && let Ok(additions) = old.delta(db, new)
        {
            if additions == 0 {
                kind = "unchanged";
            } else {
                let tail = Raw::load(db, Some(old.last))?;
                if tail.points.len() == additions as usize && prefix.extend(tail) {
                    kind = "append";
                }
            }
        }
        self.mark = current;
        stats["reuse"] = kind.into();
        if kind == "full" {
            drop(raw);
            Raw::load(db, None)
        } else {
            Ok(raw.unwrap())
        }
    }

    pub fn retain(&mut self, raw: Raw) -> bool {
        if self.mark.is_some() && raw.points.len() <= MAX_POINTS {
            self.data = Some(raw);
            true
        } else {
            *self = Self::default();
            false
        }
    }
}
