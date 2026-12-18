use anyhow::Result;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fmt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

#[derive(Debug)]
pub struct CompanionError {
    pub code: String,
    pub message: String,
}

impl fmt::Display for CompanionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for CompanionError {}

pub fn error(code: &'static str) -> anyhow::Error {
    CompanionError {
        code: code.into(),
        message: code.into(),
    }
    .into()
}

pub fn invalid() -> anyhow::Error {
    error("invalid_request")
}

pub fn fields(v: &Value, allowed: &[&str]) -> Result<()> {
    if v.as_object()
        .is_none_or(|o| o.keys().any(|k| !allowed.contains(&k.as_str())))
    {
        return Err(invalid());
    }
    Ok(())
}

pub fn string<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v[key].as_str().ok_or_else(invalid)
}

pub fn limit(v: &Value) -> Result<usize> {
    match v.get("limit") {
        None => Ok(25),
        Some(n) => n
            .as_u64()
            .filter(|i| (1..=100).contains(i))
            .map(|i| i as usize)
            .ok_or_else(invalid),
    }
}

pub fn ids(v: &Value) -> Result<Vec<&str>> {
    let Some(ids) = v.get("project_ids") else {
        return Ok(vec![]);
    };
    ids.as_array()
        .filter(|a| a.len() <= 100)
        .ok_or_else(invalid)?
        .iter()
        .map(|s| s.as_str().ok_or_else(invalid))
        .collect()
}

pub fn token<const N: usize>() -> Result<String> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes)?;
    Ok(hex::encode(bytes))
}

#[derive(Default)]
struct Registry {
    by_key: HashMap<(PathBuf, &'static str), HashMap<Arc<str>, String>>,
    by_id: HashMap<String, (PathBuf, &'static str, Arc<str>)>,
    bytes: usize,
}

/// IDs are random, stable for this collector instance, and scoped to the
/// supplied home. No path digest can be matched across collector restarts.
#[derive(Default)]
pub struct Handles(Mutex<Registry>);

impl Handles {
    pub fn issue(&self, home: &Path, kind: &'static str, key: &str) -> Result<String> {
        let mut r = self.0.lock().map_err(|_| error("query_failed"))?;
        let ns = (home.to_owned(), kind);
        if let Some(id) = r.by_key.get(&ns).and_then(|m| m.get(key)) {
            return Ok(id.clone());
        }
        let bytes = r.bytes + home.as_os_str().len() + key.len();
        if r.by_id.len() >= 100_000 || bytes > 32 * 1024 * 1024 {
            return Err(error("scope_too_large"));
        }
        let id = format!("{kind}_{}", token::<16>()?);
        let key = Arc::<str>::from(key);
        r.by_id.insert(id.clone(), (home.into(), kind, key.clone()));
        r.by_key.entry(ns).or_default().insert(key, id.clone());
        r.bytes = bytes;
        Ok(id)
    }

    pub fn projects(&self, home: &Path, ids: &[&str]) -> Result<Vec<String>> {
        let r = self.0.lock().map_err(|_| error("query_failed"))?;
        ids.iter()
            .map(|id| {
                r.by_id
                    .get(*id)
                    .filter(|(h, k, key)| h == home && *k == "project" && !key.trim().is_empty())
                    .map(|(_, _, key)| key.to_string())
                    .ok_or_else(|| error("selection_expired"))
            })
            .collect()
    }
}

pub fn named(kind: &str, id: String) -> Value {
    json!({"label":format!("{kind} {}",&id[id.len()-6..]),"id":id})
}

pub fn scalar_fields(v: &Value, keys: &str) -> Value {
    keys.split_ascii_whitespace()
        .map(|k| {
            let x = &v[k];
            (
                k.to_owned(),
                if x.is_boolean() || x.is_number() {
                    x.clone()
                } else {
                    Value::Null
                },
            )
        })
        .collect()
}

pub fn stamp(v: &Value) -> &str {
    v.as_str()
        .filter(|s| s.len() <= 40 && chrono::DateTime::parse_from_rfc3339(s).is_ok())
        .unwrap_or("")
}

pub fn identifier(s: &str) -> bool {
    (1..=100).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
}
