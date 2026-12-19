//! Narrow maintenance lane for known pagination gaps. It does not discover
//! new archived tasks, restore plaintext files or request extra captures.
mod chain;
mod index;
mod install;
mod replay;
mod stream;
mod worker;

use crate::{counters::GAP, inventory::Physical, parser::Parsed};
use anyhow::{Context, Result, ensure};
use chain::Chain;
use index::Index;
use replay::Replay;
pub(crate) use replay::{Projection, verify_counter};
use rusqlite::{Connection, TransactionBehavior};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const QUANTUM: Duration = Duration::from_millis(200);
const UNAVAILABLE: &str = "paginated_history_source_unavailable";
const LEGACY: &str = "PaginatedHistoryError: paginated_history_source_unavailable";

#[derive(Default)]
pub struct ArchiveRecovery {
    worker: Option<worker::Worker>,
    last: i64,
    failed: std::collections::BTreeMap<i64, Instant>,
}

struct Pending {
    id: i64,
    key: String,
    generation: Option<i64>,
    epoch: u64,
    invalidated: bool,
    reason: String,
    ledger: String,
    chain: Chain,
    replay: Option<Replay>,
}

struct Ready {
    job: Box<Pending>,
    parsed: Parsed,
}

impl Pending {
    fn advance(&mut self, started: Instant) -> Result<Option<Parsed>> {
        if self.replay.is_none() {
            let Some(opening) = self.chain.advance(started)? else {
                return Ok(None);
            };
            let leaf = self.chain.current_leaf()?;
            self.replay = Some(Replay::new(leaf, opening)?);
        }
        self.replay.as_mut().unwrap().advance(started)
    }
}

impl ArchiveRecovery {
    fn select(
        &mut self,
        db: &Connection,
        home: &Path,
        root: &Path,
    ) -> Result<Option<Box<Pending>>> {
        self.failed
            .retain(|_, at| at.elapsed() < Duration::from_secs(3600));
        let mut query = db.prepare_cached(
            "select s.source_id,s.source_key,s.path,s.stale_reason,g.generation_id,
                m.key is not null
             from ledger_sources s left join ledger_generations g
             on s.source_id=g.source_id and g.status='trusted'
             left join schema_meta m on m.key='history-invalidation-pending:'||s.source_key
             where s.is_stale=1 and (s.stale_reason in (?1,?2,?3)
                 or (s.stale_reason=?5 and m.key is not null))
             order by s.source_id<=?4,s.source_id",
        )?;
        let mut rows = query.query((
            GAP,
            UNAVAILABLE,
            LEGACY,
            self.last,
            crate::checkpoint::DEPENDENCY,
        ))?;
        while let Some(row) = rows.next()? {
            let id = row.get(0)?;
            if self.failed.contains_key(&id) {
                continue;
            }
            self.last = id;
            let path = PathBuf::from(row.get::<_, String>(2)?);
            let owner = Physical::parse(&path).context("unrecognized archive path")?;
            let index = Index::load(home, root)?;
            let chain = Chain::begin(index, &path, &owner.physical)?;
            let key: String = row.get(1)?;
            return Ok(Some(Box::new(Pending {
                epoch: crate::invalidate::epoch(db, &key)?,
                invalidated: row.get(5)?,
                id,
                key,
                reason: row.get(3)?,
                generation: row.get(4)?,
                ledger: usage_ledger::file_identity(db)?,
                chain,
                replay: None,
            })));
        }
        Ok(None)
    }

    fn prepare(&mut self, db: &Connection, home: &Path, root: &Path) -> Result<Option<Ready>> {
        let home = std::path::absolute(home)?;
        let root = std::path::absolute(root)?;
        ensure!(
            root.parent().is_some() && crate::project::checked(&root, &home).is_some(),
            "unadmitted archive root"
        );
        let Some(worker) = &self.worker else {
            if let Some(job) = self.select(db, &home, &root)? {
                self.worker = Some(worker::Worker::start(job)?);
            }
            return Ok(None);
        };
        if !worker.matches(&home, &root, &usage_ledger::file_identity(db)?) {
            self.worker = None;
            anyhow::bail!("archive scope changed");
        }
        if !worker.finished() {
            return Ok(None);
        }
        let mut result = self.worker.take().unwrap().finish()?;
        if result.reopen_append()? {
            let mut job = result.job;
            job.replay.as_mut().unwrap().partial = Some(result.parsed);
            let Some(parsed) = job.advance(Instant::now())? else {
                self.worker = Some(worker::Worker::start(job)?);
                return Ok(None);
            };
            result = Ready { job, parsed };
        }
        result.job.chain.index.verify(&result.job.chain.pins)?;
        Ok(Some(result))
    }

    /// Collect completed proof. Archive rejection cannot roll back a separate,
    /// successful live capture. Never surface a decoder error or source name.
    pub fn advance(
        &mut self,
        db: &mut Connection,
        home: &Path,
        root: &Path,
    ) -> Result<Option<usize>> {
        let result = self.prepare(db, home, root).and_then(|ready| {
            let Some(ready) = ready else { return Ok(None) };
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let n = ready.install(&tx)?;
            tx.commit()?;
            Ok(Some(n))
        });
        if result.is_err() {
            self.failed.insert(self.last, Instant::now());
        }
        result
    }

    pub fn pending(&self) -> bool {
        self.worker.is_some()
    }
}

impl Ready {
    /// A long scan can finish before the next scheduled capture. Only a
    /// proven append to the same active page may reuse that parsed prefix.
    fn reopen_append(&mut self) -> Result<bool> {
        let replay = self.job.replay.as_mut().context("missing replay")?;
        let source = &replay.inventory.files[0];
        if source.compressed.is_some() || source.stable().is_ok() {
            return Ok(false);
        }
        let next = self.job.chain.appended()?;
        let offset = self.parsed.guards.offset;
        let windows = next.windows(offset, &mut 0)?;
        ensure!(
            windows.guards(offset) == self.parsed.guards,
            "archive prefix changed"
        );
        replay.timing.extend_size(next.stamp.size, &windows.tail)?;
        self.job.chain.pins[0] = next.clone();
        replay.inventory.files[0] = next;
        Ok(true)
    }

    fn install(mut self, db: &Connection) -> Result<usize> {
        let replay = self.job.replay.take().context("missing replay")?;
        install::publish(db, &self.job, replay, self.parsed)
    }
}
