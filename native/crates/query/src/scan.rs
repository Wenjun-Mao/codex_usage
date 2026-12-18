use crate::{
    Project, Selection, Tokens, Totals,
    lineage::{Context, Resolver},
};
use anyhow::{Context as _, Result, bail, ensure};
use chrono::{DateTime, Utc};
use rusqlite::Connection;
use rustc_hash::FxHashMap as Map;
use usage_account::Prices;

#[derive(Default)]
struct Strings {
    ids: Map<String, usize>,
}
impl Strings {
    fn id(&mut self, s: &str) -> usize {
        if let Some(id) = self.ids.get(s) {
            return *id;
        }
        let i = self.ids.len();
        self.ids.insert(s.to_owned(), i);
        i
    }
    fn finish(self) -> Vec<String> {
        let mut v = vec![String::new(); self.ids.len()];
        for (s, i) in self.ids {
            v[i] = s;
        }
        v
    }
}

struct Fact {
    stamp: i64,
    model: i64,
    context: usize,
    turn: usize,
    tokens: Tokens,
}

pub struct Event<'a> {
    pub instant: DateTime<Utc>,
    pub project: &'a Project,
    pub task: &'a str,
    pub parent: &'a str,
    pub sub: bool,
    pub turn: &'a str,
    pub model: &'a str,
    pub value: Totals,
    pub(crate) task_number: usize,
    pub(crate) turn_number: usize,
}

const FIELDS: &str =
    "e.timestamp,e.task_id,e.parent_task_id,e.usage_role,e.context_id,e.turn_id,e.model_id,
 e.input_tokens,e.cached_input_tokens,e.cache_write_input_tokens,e.output_tokens,
 e.reasoning_output_tokens,e.total_tokens";

fn collect(
    db: &Connection,
    s: &Selection,
    mut row: impl FnMut(&rusqlite::Row) -> Result<()>,
) -> Result<()> {
    if let (Some(a), Some(b)) = (s.start_us, s.end_us) {
        let mut stmt = db.prepare(&format!(
            "select {FIELDS} from ledger_usage_events e
            join ledger_generations g using(generation_id)
            join ledger_sources s using(source_id)
            where g.status='trusted' and e.timestamp_us>=? and e.timestamp_us<?
            order by s.source_key,e.source_record_index"
        ))?;
        let mut rows = stmt.query((a, b))?;
        while let Some(r) = rows.next()? {
            row(r)?;
        }
    } else {
        // For all history, walk the unique (generation_id,source_record_index)
        // index instead of making a second copy of the ledger in SQLite's sorter.
        let mut generations = db.prepare(
            "select generation_id from ledger_generations
            join ledger_sources using(source_id) where status='trusted' order by source_key",
        )?;
        let mut source = generations.query([])?;
        let mut stmt=db.prepare(&format!("select {FIELDS} from ledger_usage_events e where generation_id=? order by source_record_index"))?;
        while let Some(g) = source.next()? {
            let mut rows = stmt.query([g.get::<_, i64>(0)?])?;
            while let Some(r) = rows.next()? {
                row(r)?;
            }
        }
    }
    Ok(())
}

/// Read and interpret a complete, pinned range. Intern repeated metadata so
/// later parent identities can be used without re-reading the event table.
pub fn visit(
    db: &Connection,
    s: &Selection,
    prices: &Prices,
    mut f: impl FnMut(&Event) -> Result<()>,
) -> Result<()> {
    ensure!(
        !db.is_autocommit(),
        "usage selection requires a pinned read transaction"
    );
    let mut projects = Resolver::new(db, s)?;
    let mut strings = Strings::default();
    let mut contexts = Vec::new();
    let mut index = Map::default();
    let mut rows = Vec::new();
    let mut checked = [0_i64; 6];
    collect(db, s, |r| {
        let stamp = DateTime::parse_from_rfc3339(r.get_ref(0)?.as_str()?)?.timestamp_micros();
        let task = strings.id(r.get_ref(1)?.as_str()?);
        let parent = strings.id(r.get_ref(2)?.as_str()?);
        let sub = match r.get_ref(3)?.as_str()? {
            "root" => false,
            "subagent" => true,
            _ => bail!("invalid usage role"),
        };
        let c = Context {
            task,
            parent,
            sub,
            context: r.get(4)?,
        };
        projects.record(c)?;
        let context = *index.entry(c).or_insert_with(|| {
            contexts.push(c);
            contexts.len() - 1
        });
        let turn = strings.id(r.get_ref(5)?.as_str()?);
        let mut tokens = [0_i64; 6];
        for (i, t) in tokens.iter_mut().enumerate() {
            *t = r.get(i + 7)?;
            ensure!(*t >= 0, "negative usage value");
            checked[i] = checked[i].checked_add(*t).context("token sum overflow")?;
        }
        rows.push(Fact {
            stamp,
            turn,
            context,
            model: r.get(6)?,
            tokens,
        });
        Ok(())
    })?;
    let strings = strings.finish();
    let resolved = contexts
        .iter()
        .map(|&c| projects.resolve(c, &strings[c.task]))
        .collect::<Vec<_>>();
    for fact in rows {
        let Some(project) = resolved[fact.context].at(fact.stamp) else {
            continue;
        };
        let c = contexts[fact.context];
        let model = prices.model(fact.model)?;
        let value = Totals::response(fact.tokens, model.quote(fact.tokens, fact.stamp))?;
        let instant =
            DateTime::from_timestamp_micros(fact.stamp).context("timezone conversion overflow")?;
        f(&Event {
            project,
            task: &strings[c.task],
            parent: &strings[c.parent],
            sub: c.sub,
            instant,
            turn: &strings[fact.turn],
            model: &model.name,
            value,
            task_number: c.task,
            turn_number: fact.turn,
        })?;
    }
    Ok(())
}
