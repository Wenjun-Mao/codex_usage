//! Bounded immutable observations. Only the requested page is decoded;
//! continuation does not open SQLite or refresh the filesystem inventory.
use crate::contract::{error, invalid, token};
use anyhow::Result;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

const MAX_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone)]
pub struct Row {
    bytes: Arc<[u8]>,
    id: Arc<str>,
    cost: f64,
    tokens: i64,
}

#[derive(Default)]
pub struct Rows {
    bytes: usize,
    groups: BTreeMap<&'static str, Vec<Row>>,
    selections: HashMap<String, usage_storage::Selection>,
}

impl Rows {
    pub fn storage(scope: &[String]) -> Self {
        Self {
            bytes: scope.iter().map(String::len).sum(),
            ..Self::default()
        }
    }

    pub fn add_tree(
        &mut self,
        row: Value,
        root: &str,
        selection: usage_storage::Selection,
    ) -> Result<()> {
        let handle = row["id"].as_str().ok_or_else(invalid)?.to_owned();
        self.bytes += root.len() + handle.len() + size_of::<usage_storage::Selection>();
        self.add("tree", row)?;
        self.selections.insert(handle, selection);
        Ok(())
    }

    pub fn add(&mut self, dimension: &'static str, row: Value) -> Result<()> {
        let bytes = serde_json::to_vec(&row)?;
        self.bytes += bytes.len();
        if self.bytes > MAX_BYTES {
            return Err(error("scope_too_large"));
        }
        self.groups.entry(dimension).or_default().push(Row {
            bytes: bytes.into(),
            id: row["id"].as_str().unwrap_or_default().into(),
            tokens: row["usage"]["total_tokens"].as_i64().unwrap_or_default(),
            cost: row["api_cost"]["total_usd"].as_f64().unwrap_or_default(),
        });
        Ok(())
    }
    fn get(&self, dim: &str) -> &[Row] {
        self.groups.get(dim).map_or(&[], Vec::as_slice)
    }
    pub fn count(&self, dim: &str) -> usize {
        self.get(dim).len()
    }
    pub fn sorted(&self, dim: &'static str, metric: &str) -> Self {
        let mut rows = self.get(dim).to_vec();
        if !matches!(dim, "day" | "hour") {
            rows.sort_unstable_by(|a, b| {
                let order = if metric == "tokens" {
                    b.tokens.cmp(&a.tokens)
                } else {
                    b.cost.total_cmp(&a.cost)
                };
                order.then_with(|| a.id.cmp(&b.id))
            });
        }
        Self {
            bytes: rows.iter().map(|r| r.bytes.len()).sum(),
            groups: BTreeMap::from([(dim, rows)]),
            ..Self::default()
        }
    }
}

pub struct Observation {
    pub envelope: Value,
    pub rows: Rows,
    pub summary: Value,
}

impl Observation {
    pub fn page(envelope: Value, rows: Rows) -> Self {
        Self {
            envelope,
            rows,
            summary: Value::Null,
        }
    }
    pub fn result(&self) -> Value {
        let mut result = self.envelope.clone();
        result["data"] = self.summary.clone();
        result
    }
}

struct Entry {
    id: String,
    home: PathBuf,
    expires: Instant,
    size: usize,
    cache_key: Option<Value>,
    observation: Arc<Observation>,
}

#[derive(Clone)]
struct Cursor {
    snapshot: String,
    kind: &'static str,
    dimension: &'static str,
    offset: usize,
    limit: usize,
}

#[derive(Default)]
pub struct Store {
    entries: VecDeque<Entry>,
    cursors: VecDeque<(String, Cursor)>,
}

impl Store {
    fn prune(&mut self) {
        let now = Instant::now();
        self.entries.retain(|e| e.expires > now);
        self.cursors
            .retain(|(_, c)| self.entries.iter().any(|e| e.id == c.snapshot));
    }

    pub fn selection(
        &self,
        home: &Path,
        id: &str,
        handle: &str,
    ) -> Result<usage_storage::Selection> {
        let entry = self
            .entries
            .iter()
            .find(|e| e.id == id && e.home == home && e.expires > Instant::now())
            .ok_or_else(|| error("snapshot_expired"))?;
        entry
            .observation
            .rows
            .selections
            .get(handle)
            .cloned()
            .ok_or_else(|| error("selection_expired"))
    }

    pub fn cached(&mut self, home: &Path, key: &Value) -> Option<Arc<Observation>> {
        self.prune();
        self.entries
            .iter()
            .find(|e| e.home == home && e.cache_key.as_ref() == Some(key))
            .map(|e| e.observation.clone())
    }

    pub fn insert(
        &mut self,
        home: &Path,
        cache_key: Option<Value>,
        data: Arc<Observation>,
    ) -> Result<String> {
        self.prune();
        let size = data.rows.bytes
            + serde_json::to_vec(&(&data.summary, &data.envelope, &cache_key))?.len();
        if size > MAX_BYTES {
            return Err(error("scope_too_large"));
        }
        let id = token::<24>()?;
        while self.entries.len() >= 8
            || self.entries.iter().map(|e| e.size).sum::<usize>() + size > MAX_BYTES
        {
            self.entries.pop_front();
        }
        self.entries.push_back(Entry {
            id: id.clone(),
            home: home.into(),
            expires: Instant::now() + Duration::from_secs(600),
            size,
            cache_key,
            observation: data,
        });
        self.prune();
        Ok(id)
    }

    pub fn first(
        &mut self,
        home: &Path,
        obs: Observation,
        kind: &'static str,
        dimension: &'static str,
        limit: usize,
    ) -> Result<Value> {
        let snapshot = self.insert(home, None, Arc::new(obs))?;
        self.page(
            home,
            Cursor {
                snapshot,
                kind,
                dimension,
                offset: 0,
                limit,
            },
        )
    }

    pub fn next(&mut self, home: &Path, kind: &str, id: &str) -> Result<Value> {
        self.prune();
        let (_, cursor) = self
            .cursors
            .iter()
            .find(|(key, _)| key == id)
            .ok_or_else(|| error("snapshot_expired"))?;
        if kind != cursor.kind {
            return Err(invalid());
        }
        self.page(home, cursor.clone())
    }

    fn page(&mut self, home: &Path, c: Cursor) -> Result<Value> {
        let e = self
            .entries
            .iter()
            .find(|e| e.id == c.snapshot && e.home == home)
            .ok_or_else(|| error("snapshot_expired"))?;
        let rows = e.observation.rows.get(c.dimension);
        let end = (c.offset + c.limit).min(rows.len());
        let items = rows[c.offset..end]
            .iter()
            .map(|r| serde_json::from_slice::<Value>(&r.bytes))
            .collect::<serde_json::Result<Vec<_>>>()?;
        let mut result = e.observation.envelope.clone();
        result["snapshot_id"] = c.snapshot.clone().into();
        let dimension = c.dimension;
        let next = if end < rows.len() {
            let id = token::<24>()?;
            if self.cursors.len() >= 1000 {
                self.cursors.pop_front();
            }
            self.cursors
                .push_back((id.clone(), Cursor { offset: end, ..c }));
            Some(id)
        } else {
            None
        };
        result["data"] = json!({"dimension":dimension,"rows":items,"total_rows":rows.len(),
            "truncated":next.is_some(),"next_cursor":next});
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prune_and_expire() -> Result<()> {
        let home = Path::new("fixture");
        let mut store = Store::default();
        let insert = |s: &mut Store| {
            let mut rows = Rows::default();
            for i in 0..2 {
                rows.add("project", json!({"id":i}))?;
            }
            s.first(
                home,
                Observation::page(json!({}), rows),
                "projects",
                "project",
                1,
            )
        };
        let p = insert(&mut store)?;
        let cursor = p["data"]["next_cursor"].as_str().unwrap();
        store.entries[0].expires = Instant::now();
        assert_eq!(
            store
                .next(home, "projects", cursor)
                .unwrap_err()
                .to_string(),
            "snapshot_expired"
        );
        for _ in 0..9 {
            insert(&mut store)?;
        }
        assert_eq!(store.entries.len(), 8);
        assert_eq!(store.cursors.len(), 8);
        let large = Rows {
            bytes: MAX_BYTES + 1,
            ..Default::default()
        };
        assert!(
            store
                .first(
                    home,
                    Observation::page(json!({}), large),
                    "projects",
                    "project",
                    1
                )
                .is_err()
        );
        Ok(())
    }
}
