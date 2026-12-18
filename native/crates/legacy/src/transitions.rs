use crate::history::Choices;
use anyhow::{Context, Result};
use rusqlite::{Connection, Row, params};
use std::collections::HashSet;

const FIELDS: &str = "owner_thread_id,source_key,source_label,target_key,target_label,
 effective_from,confidence,evidence_json,thread_ids_json";
const NORMALIZED: &str = "owner_task_id,source_key,source_label,target_key,target_label,
 effective_from,confidence,evidence_json,task_ids_json";

#[derive(Hash, PartialEq, Eq)]
pub struct Transition {
    owner: String,
    from: String,
    label: String,
    target: String,
    name: String,
    at: String,
    confidence: i64,
    evidence: String,
    tasks: String,
}

impl Transition {
    fn load(row: &Row) -> rusqlite::Result<Self> {
        Ok(Self {
            owner: row.get(0)?,
            from: row.get(1)?,
            label: row.get(2)?,
            target: row.get(3)?,
            name: row.get(4)?,
            at: row.get(5)?,
            confidence: row.get(6)?,
            evidence: row.get(7)?,
            tasks: row.get(8)?,
        })
    }

    fn matches(&self, source: &str, choices: &Choices) -> Result<bool> {
        let related: Vec<String> = serde_json::from_str(if self.tasks.is_empty() {
            "[]"
        } else {
            &self.tasks
        })
        .context("legacy project transition has invalid task IDs")?;
        Ok(related
            .iter()
            .chain([&self.owner])
            .filter_map(|t| choices.get(t))
            .all(|p| p == source))
    }
}

pub fn prune(db: &Connection, ledger: &str, choices: &Choices) -> Result<HashSet<Transition>> {
    let mut retained = HashSet::new();
    let mut remove = vec![];
    let mut stmt = db.prepare(&format!("select {FIELDS},rowid from project_transitions"))?;
    for pair in stmt.query_map([], |row| {
        Ok((Transition::load(row)?, row.get::<_, i64>(9)?))
    })? {
        let (t, id) = pair?;
        if t.matches(ledger, choices)? {
            retained.insert(t);
        } else {
            remove.push(id);
        }
    }
    for id in remove {
        db.prepare_cached("delete from project_transitions where rowid=?")?
            .execute([id])?;
    }
    Ok(retained)
}

pub fn merge(
    db: &Connection,
    from: &Connection,
    path: &str,
    choices: &Choices,
    seen: &mut HashSet<Transition>,
) -> Result<()> {
    let mut query = from.prepare(&format!("select {FIELDS} from project_transitions"))?;
    let mut add = db.prepare(&format!(
        "insert into project_transitions({FIELDS}) values(?,?,?,?,?,?,?,?,?)"
    ))?;
    for t in query.query_map([], Transition::load)? {
        let t = t?;
        if !seen.contains(&t) && t.matches(path, choices)? {
            add.execute(params![
                t.owner,
                t.from,
                t.label,
                t.target,
                t.name,
                t.at,
                t.confidence,
                t.evidence,
                t.tasks
            ])?;
            seen.insert(t);
        }
    }
    Ok(())
}

pub fn sync(db: &Connection) -> Result<bool> {
    let desired = format!(
        "select {FIELDS} from project_transitions order by effective_from,source_key,target_key"
    );
    let mut left = db.prepare(&desired)?;
    let mut right = db.prepare(&format!(
        "select {NORMALIZED} from ledger_transitions order by transition_id"
    ))?;
    let (mut l, mut r) = (left.query([])?, right.query([])?);
    loop {
        match (l.next()?, r.next()?) {
            (None, None) => return Ok(false),
            (Some(a), Some(b)) if Transition::load(a)? == Transition::load(b)? => (),
            _ => break,
        }
    }
    drop((l, r));
    db.execute("delete from ledger_transitions", [])?;
    db.execute(
        &format!("insert into ledger_transitions({NORMALIZED}) {desired}"),
        [],
    )?;
    Ok(true)
}
