//! Resolve project identity before filtering. The selected interval is the
//! complete source of parent identities; the task graph has a different job.
use crate::Selection;
use anyhow::{Context as _, Result};
use chrono::DateTime;
use rusqlite::Connection;
use rustc_hash::{FxHashMap as Map, FxHashSet as Set};
use serde::Serialize;

#[derive(Clone, Debug, Default, Serialize, PartialEq, Eq)]
pub struct Project {
    pub key: String,
    pub label: String,
    pub aliases: Vec<String>,
    #[serde(skip)]
    pub git: bool,
}

impl Project {
    fn replaced(&self, with: &Project) -> Self {
        let mut result = with.clone();
        result.aliases.clear();
        for key in std::iter::once(&self.key)
            .chain(&self.aliases)
            .chain(&with.aliases)
        {
            if !key.is_empty() && key != &with.key && !result.aliases.contains(key) {
                result.aliases.push(key.clone());
            }
        }
        result
    }
    fn inherit(&self, parent: Option<&Project>) -> Self {
        match parent {
            Some(p) if !self.git || p.aliases.contains(&self.key) => self.replaced(p),
            _ => self.clone(),
        }
    }
    pub fn selected(&self, filter: &[String]) -> bool {
        filter.is_empty()
            || filter.binary_search(&self.key).is_ok()
            || self.aliases.iter().any(|k| filter.binary_search(k).is_ok())
    }
}

#[derive(Clone, Debug)]
pub struct Transition {
    pub source: String,
    pub source_label: String,
    pub target: Project,
    pub at_us: i64,
    pub tasks: Vec<String>,
}

pub fn transitions(db: &Connection) -> Result<Vec<Transition>> {
    let mut stmt=db.prepare("select source_key, source_label,target_key,target_label,effective_from,task_ids_json from ledger_transitions order by effective_from,source_key,target_key")?;
    let mut rows = stmt.query([])?;
    let mut rules = Vec::new();
    while let Some(row) = rows.next()? {
        let Ok(at) = DateTime::parse_from_rfc3339(row.get_ref(4)?.as_str()?) else {
            continue;
        };
        let task_json = row.get_ref(5)?.as_str()?;
        rules.push(Transition {
            source: row.get(0)?,
            source_label: row.get(1)?,
            target: Project {
                key: row.get(2)?,
                label: row.get(3)?,
                git: true,
                ..Default::default()
            },
            at_us: at.timestamp_micros(),
            tasks: if task_json.is_empty() {
                vec![]
            } else {
                serde_json::from_str(task_json)?
            },
        });
    }
    rules.sort_by_key(|r| r.at_us);
    Ok(rules)
}

pub fn contexts(db: &Connection) -> Result<Map<i64, Project>> {
    let mut stmt=db.prepare("select context_id, project_key,label,project_aliases_json,ledger_contexts.repository_url<>'' from ledger_contexts join ledger_projects using(project_id)")?;
    let mut rows = stmt.query([])?;
    let mut projects = Map::default();
    while let Some(row) = rows.next()? {
        let aliases = row.get_ref(3)?.as_str()?;
        projects.insert(
            row.get(0)?,
            Project {
                key: row.get(1)?,
                label: row.get(2)?,
                aliases: if aliases.is_empty() {
                    vec![]
                } else {
                    serde_json::from_str(aliases)?
                },
                git: row.get(4)?,
            },
        );
    }
    Ok(projects)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Context {
    pub task: usize,
    pub parent: usize,
    pub context: i64,
    pub sub: bool,
}

pub(crate) struct Resolver<'a> {
    base: Map<i64, Project>,
    last: Map<usize, Context>,
    resolved: Map<usize, Project>,
    pub rules: Vec<Transition>,
    selection: &'a Selection,
}

impl<'a> Resolver<'a> {
    pub fn new(db: &Connection, selection: &'a Selection) -> Result<Self> {
        Ok(Self {
            base: contexts(db)?,
            last: Map::default(),
            resolved: Map::default(),
            rules: if selection.transitions {
                transitions(db)?
            } else {
                vec![]
            },
            selection,
        })
    }
    pub fn record(&mut self, c: Context) -> Result<()> {
        if self
            .base
            .get(&c.context)
            .context("missing event project")?
            .git
        {
            self.last.insert(c.task, c);
        }
        Ok(())
    }

    // Unwind explicitly so malformed ancestry cannot exhaust the stack.
    fn parent(&mut self, mut id: usize) -> Option<&Project> {
        let original = id;
        let mut path = Vec::new();
        let mut seen = Set::default();
        let mut value = loop {
            if let Some(p) = self.resolved.get(&id) {
                break Some(p.clone());
            }
            let Some(&c) = self.last.get(&id) else {
                break None;
            };
            if !seen.insert(id) {
                break Some(self.base[&c.context].clone());
            }
            path.push(c);
            id = c.parent;
        };
        while let Some(c) = path.pop() {
            let p = self.base[&c.context].inherit(value.as_ref());
            self.resolved.insert(c.task, p.clone());
            value = Some(p);
        }
        self.resolved.get(&original)
    }
    pub fn resolve(&mut self, c: Context, task: &str) -> Variants {
        let parent = self.parent(c.parent).cloned();
        let p = self.base[&c.context].inherit(parent.as_ref());
        let keep = |v: Project| v.selected(&self.selection.projects).then_some(v);
        let mut moved = Vec::new();
        for r in &self.rules {
            if p.key == r.source && (r.tasks.is_empty() || r.tasks.iter().any(|s| s == task)) {
                moved.push((r.at_us, keep(p.replaced(&r.target))));
            }
        }
        Variants {
            initial: keep(p),
            moved,
        }
    }
}

pub(crate) struct Variants {
    initial: Option<Project>,
    moved: Vec<(i64, Option<Project>)>,
}
impl Variants {
    pub fn at(&self, stamp: i64) -> Option<&Project> {
        match self.moved.partition_point(|(t, _)| *t <= stamp) {
            0 => self.initial.as_ref(),
            i => self.moved[i - 1].1.as_ref(),
        }
    }
}
