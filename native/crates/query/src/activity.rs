use crate::{Event, Selection, Totals, visit};
use anyhow::Result;
use chrono::NaiveDate;
use rusqlite::Connection;
use rustc_hash::{FxHashMap as Map, FxHashSet as Set};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Default, Debug)]
pub struct Task {
    pub parent: String,
    pub title: String,
    pub sub: bool,
    pub root: String,
}
impl Task {
    pub fn role(&self) -> &'static str {
        if self.sub { "Subagent" } else { "Root" }
    }
    pub fn label(&self, id: &str) -> String {
        let title = self.title.trim();
        if title.is_empty() || title == id {
            format!("{} {}", self.role(), id.chars().take(8).collect::<String>())
        } else {
            title.to_string()
        }
    }
}
pub type Tasks = Map<String, Task>;

fn root<'a>(mut id: &'a str, tasks: &'a Tasks) -> &'a str {
    let mut path = Vec::new();
    let mut seen = Map::default();
    loop {
        if let Some(&n) = seen.get(id) {
            return path[n..].iter().copied().min().unwrap();
        }
        let Some(t) = tasks.get(id) else { return id };
        if !t.root.is_empty() {
            return &t.root;
        }
        if t.parent.is_empty() || t.parent == id || !tasks.contains_key(&t.parent) {
            return id;
        }
        seen.insert(id, path.len());
        path.push(id);
        id = &t.parent;
    }
}

pub fn tasks(db: &Connection) -> Result<Tasks> {
    let mut q = db.prepare("select task_id,parent_task_id,usage_role,title from ledger_tasks")?;
    let mut rows = q.query([])?;
    let mut result = Map::default();
    while let Some(r) = rows.next()? {
        result.insert(
            r.get::<_, String>(0)?,
            Task {
                parent: r.get(1)?,
                title: r.get(3)?,
                sub: r.get_ref(2)?.as_str()? == "subagent",
                root: String::new(),
            },
        );
    }
    for id in result.keys().cloned().collect::<Vec<_>>() {
        let root = root(&id, &result).to_owned();
        result.get_mut(&id).unwrap().root = root;
    }
    Ok(result)
}

#[derive(Default)]
struct Row {
    totals: Totals,
    projects: BTreeMap<String, String>,
}
#[derive(Default)]
struct Csv {
    days: BTreeMap<NaiveDate, BTreeMap<String, Row>>,
}
impl Csv {
    fn add(&mut self, day: NaiveDate, r: &Event) {
        let agents = self.days.entry(day).or_default();
        if !agents.contains_key(r.task) {
            agents.insert(r.task.into(), Row::default());
        }
        let row = agents.get_mut(r.task).unwrap();
        row.totals.add(&r.value);
        if !row.projects.contains_key(&r.project.key) {
            row.projects
                .insert(r.project.key.clone(), r.project.label.clone());
        }
    }
    fn finish(self, s: &Selection, tasks: Tasks) -> Result<Value> {
        let mut writer = csv::Writer::from_writer(Vec::new());
        writer.write_record([
            "date",
            "agent_id",
            "agent_label",
            "role",
            "root_task_id",
            "project_keys",
            "project_labels",
            "input_tokens",
            "cached_input_tokens",
            "output_tokens",
            "reasoning_tokens",
            "total_tokens",
            "responses",
        ])?;
        let mut n = 0;
        for (day, agents) in self.days {
            for (id, row) in agents {
                let task = &tasks[&id];
                let (keys, labels): (Vec<_>, Vec<_>) = row.projects.into_iter().unzip();
                let [input, cache, _, output, reasoning, total] = row.totals.tokens;
                writer.serialize((
                    day.to_string(),
                    &id,
                    task.label(&id),
                    task.role(),
                    &task.root,
                    keys.join("; "),
                    labels.join("; "),
                    input,
                    cache,
                    output,
                    reasoning,
                    total,
                    row.totals.responses,
                ))?;
                n += 1;
            }
        }
        Ok(
            json!({"filename":s.csv_filename(),"row_count":n,"csv":String::from_utf8(writer.into_inner()?)?}),
        )
    }
}

pub fn export(db: &Connection, s: &Selection) -> Result<Value> {
    let mut tasks = tasks(db)?;
    let mut csv = Csv::default();
    let prices = usage_account::price_book(db)?;
    let mut missing = Set::default();
    visit(db, s, &prices, |r| {
        if !tasks.contains_key(r.task) {
            tasks.insert(
                r.task.into(),
                Task {
                    parent: r.parent.into(),
                    sub: r.sub,
                    ..Default::default()
                },
            );
            missing.insert(r.task.to_owned());
        }
        csv.add(r.instant.with_timezone(&s.timezone).date_naive(), r);
        Ok(())
    })?;
    if !missing.is_empty() {
        for task in tasks.values_mut() {
            task.root.clear();
        }
        for id in tasks.keys().cloned().collect::<Vec<_>>() {
            let top = root(&id, &tasks).to_owned();
            tasks.get_mut(&id).unwrap().root = top;
        }
    }
    csv.finish(s, tasks)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chain_with_cycle_and_missing() {
        let tasks: Tasks = [
            ("d", "c"),
            ("c", "b"),
            ("b", "c"),
            ("x", "missing"),
            ("y", "x"),
        ]
        .into_iter()
        .map(|(id, p)| {
            (
                id.to_owned(),
                Task {
                    parent: p.into(),
                    ..Default::default()
                },
            )
        })
        .collect();
        assert_eq!(root("d", &tasks), "b");
        assert_eq!(root("y", &tasks), "x");
    }
}
