use crate::source::Cache;
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension};
use serde_json::{Value, json};
use std::{cmp::Ordering, collections::BTreeMap};

const USAGE: &str = "record_index,timestamp,timestamp_us,session_id,turn_id,model,effort,
 collaboration_mode,project_key,project_label,project_aliases_json,cwd,git_repository_url,
 git_branch,parent_thread_id,usage_role,input_tokens,cached_input_tokens,cache_write_input_tokens,
 output_tokens,reasoning_output_tokens,total_tokens";
const META: &str = "session_id,cwd,project_key,project_label,project_aliases_json,
 git_repository_url,git_branch,memory_mode,has_base_instructions";
const CANDIDATES: &str = "candidate_index,timestamp,timestamp_us,thread_id,raw_path,source";
const IMAGES: &str = "tool_call_id,timestamp,timestamp_us,task_id,root_task_id,usage_role,turn_id,
 project_key,project_label,kind,outcome,output_count,output_width,output_height,output_format,
 quality,evidence_json,usage_json";

pub fn images(db: &Connection) -> Result<bool> {
    Ok(db
        .prepare_cached(
            "select 1 from sqlite_schema where type='table' and name='image_operations'",
        )?
        .exists([])?)
}

#[derive(PartialEq, Eq, Debug)]
pub enum Relation {
    SameOrPrefix,
    Extends,
    Conflict,
}

fn checkpoint(db: &Connection, key: &str) -> Result<Option<i64>> {
    Ok(db
        .prepare_cached("select byte_offset from parser_checkpoints where file_key=?")?
        .query_row([key], |r| r.get(0))
        .optional()?)
}

// A prefix must agree in direction across every stream. Metadata is a
// single row, not a stream; it cannot be gained/lost by a nonempty history.
pub fn compare(left: &Connection, right: &Connection, key: &str) -> Result<Relation> {
    let (mut less, mut more, mut metadata_diff) = (false, false, false);
    let mut shared = false;
    for (table, columns, order) in [
        ("session_metadata", META, "file_key"),
        ("usage_records", USAGE, "record_index"),
        ("transition_candidates", CANDIDATES, "candidate_index"),
        ("image_operations", IMAGES, "tool_call_id"),
    ] {
        let select = |db: &Connection| -> Result<String> {
            if table == "image_operations" && !images(db)? {
                return Ok("select 1 where ? is null".into());
            }
            Ok(format!(
                "select {columns} from {table} where file_key=? order by {order}"
            ))
        };
        let mut a = left.prepare_cached(&select(left)?)?;
        let mut b = right.prepare_cached(&select(right)?)?;
        let n = a.column_count();
        let (mut l, mut r) = (a.query([key])?, b.query([key])?);
        loop {
            match (l.next()?, r.next()?) {
                (Some(x), Some(y)) => {
                    shared = true;
                    for i in 0..n {
                        if x.get_ref(i)? != y.get_ref(i)? {
                            return Ok(Relation::Conflict);
                        }
                    }
                }
                (None, None) => break,
                (x, _) => {
                    more |= x.is_some();
                    less |= x.is_none();
                    metadata_diff |= table == "session_metadata";
                    break;
                }
            }
        }
        if (more && less) || (metadata_diff && shared) {
            return Ok(Relation::Conflict);
        }
    }
    if !more
        && !less
        && let (Some(a), Some(b)) = (checkpoint(left, key)?, checkpoint(right, key)?)
    {
        less = a.cmp(&b) == Ordering::Less;
    }
    Ok(if less {
        Relation::Extends
    } else {
        Relation::SameOrPrefix
    })
}

pub fn keys(db: &Connection) -> Result<Vec<String>> {
    let keys = db
        .prepare("select file_key from files order by file_key")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    ensure!(
        !keys.iter().any(String::is_empty) && !keys.windows(2).any(|w| w[0] == w[1]),
        "invalid legacy file keys"
    );
    Ok(keys)
}

/// Client-correctable selection, distinct from a failed database operation.
#[derive(Debug)]
pub struct InvalidPrecedence(&'static str);

impl std::fmt::Display for InvalidPrecedence {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for InvalidPrecedence {}

pub type Choices = BTreeMap<String, String>;

pub fn choices(value: &Value) -> Result<Choices> {
    if value.is_null() {
        return Ok(Choices::new());
    }
    serde_json::from_value(value.clone())
        .context(InvalidPrecedence("precedence must be a string map"))
}

pub fn build(
    dest: Option<&Connection>,
    ledger: &str,
    caches: &[Cache],
    choices: Option<&Choices>,
) -> Result<Value> {
    let mut memberships = BTreeMap::<String, Vec<(&str, &Connection)>>::new();
    if let Some(db) = dest {
        for k in keys(db)? {
            memberships.insert(k, vec![(ledger, db)]);
        }
    }
    for cache in caches {
        for k in keys(&cache.db)? {
            memberships
                .entry(k)
                .or_default()
                .push((&cache.path, &cache.db));
        }
    }
    let (mut importable, mut identical, mut superseding) = (0usize, 0usize, 0usize);
    let mut conflicts = vec![];
    for (key, sources) in &memberships {
        let (name, mut prior) = sources[0];
        importable += usize::from(name != ledger);
        let mut conflict = false;
        for &(_, incoming) in &sources[1..] {
            match compare(prior, incoming, key)? {
                Relation::SameOrPrefix => identical += 1,
                Relation::Extends => {
                    prior = incoming;
                    superseding += 1;
                }
                Relation::Conflict => conflict = true,
            }
        }
        if conflict {
            let names = sources.iter().map(|s| s.0).collect::<Vec<_>>();
            if let Some(choices) = choices {
                ensure!(
                    choices
                        .get(key)
                        .is_some_and(|p| names.contains(&p.as_str())),
                    InvalidPrecedence(
                        "migration has divergent histories that require explicit cache precedence"
                    )
                );
            }
            conflicts.push(json!({"file_key":key,"sources":names,"reason":
                "task histories disagree on usage context, metadata, or repository-transition evidence"}));
        }
    }
    if let Some(choices) = choices {
        for (k, path) in choices {
            ensure!(
                memberships
                    .get(k)
                    .is_some_and(|s| s.iter().any(|(p, _)| p == path)),
                InvalidPrecedence("unknown migration precedence")
            );
        }
    }
    Ok(
        json!({"candidates":caches,"conflicts":conflicts,"importable_generations":importable,
        "identical_generations":identical,"superseding_generations":superseding,
        "requires_precedence":!conflicts.is_empty()}),
    )
}
