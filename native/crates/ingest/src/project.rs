use crate::state::Metadata;
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension};
use std::collections::{HashMap, HashSet};
use std::path::Path;

#[path = "checkout.rs"]
mod local;
pub(crate) use local::{checked, checkout};

#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct Project {
    pub key: String,
    pub label: String,
    pub aliases: Vec<String>,
    pub cwd: String,
    pub repository: String,
    pub branch: String,
}

pub fn normalize(remote: &str) -> String {
    let raw = remote.trim().replace('\\', "/");
    let mut key = raw.clone();
    if let Some((user, rest)) = raw.split_once('@')
        && !user.contains('/')
        && let Some((host, path)) = rest.split_once(':')
    {
        key = format!("https://{host}/{path}");
    } else if let Ok(url) = url::Url::parse(&raw)
        && matches!(url.scheme(), "https" | "http" | "ssh" | "git")
        && let Some(host) = url.host_str()
    {
        key = format!("https://{host}/{}", url.path().trim_start_matches('/'));
    }
    let key = key.trim_end_matches('/').to_lowercase();
    key.strip_suffix(".git").unwrap_or(&key).into()
}
fn alias(out: &mut Vec<String>, key: &str, value: &str) {
    if !value.is_empty() && key != value && !out.iter().any(|s| s == value) {
        out.push(value.into())
    }
}
pub fn label(key: &str) -> String {
    key.rsplit('/').next().unwrap_or(key).into()
}

impl Project {
    pub fn from_metadata(m: &Metadata, home: Option<&Path>) -> Self {
        let path = m.cwd.replace('\\', "/");
        let path = path.trim_end_matches('/');
        let cwd = path.to_lowercase();
        let mut aliases = Vec::new();
        let recorded = normalize(&m.git_repository_url);
        let checkout = if recorded.is_empty() || !m.git_commit_hash.is_empty() {
            home.and_then(|h| checkout(h, Path::new(&m.cwd)))
        } else {
            None
        };
        let local = checkout.as_ref().map(|c| c.origin.as_str()).unwrap_or("");
        let replacement = !recorded.is_empty()
            && !local.is_empty()
            && local != recorded
            && checkout
                .as_ref()
                .is_some_and(|c| c.contains(&m.git_commit_hash));
        let (key, label, repository) = if !recorded.is_empty() || !local.is_empty() {
            let key = if replacement || recorded.is_empty() {
                local
            } else {
                &recorded
            };
            alias(&mut aliases, key, &cwd);
            if replacement {
                alias(&mut aliases, key, &recorded);
            }
            let repo = if replacement || recorded.is_empty() {
                key
            } else {
                &m.git_repository_url
            };
            (key.into(), label(key), repo.into())
        } else if !cwd.is_empty() {
            (cwd, label(path), String::new())
        } else {
            (m.session_id.clone(), m.session_id.clone(), String::new())
        };
        Self {
            key,
            label,
            aliases,
            cwd: m.cwd.clone(),
            repository,
            branch: m.git_branch.clone(),
        }
    }
    pub fn inherit(&self, parent: &Self) -> Self {
        if !self.repository.is_empty() && !parent.aliases.contains(&self.key) {
            return self.clone();
        }
        let mut aliases = Vec::new();
        for a in std::iter::once(&self.key)
            .chain(&self.aliases)
            .chain(&parent.aliases)
        {
            alias(&mut aliases, &parent.key, a);
        }
        Self {
            cwd: self.cwd.clone(),
            aliases,
            ..parent.clone()
        }
    }
}

// Resolve once per parent, after all changed parser worksets are installed.
// Keep the raw checkout on each child even when its financial project moves.
#[derive(Default)]
pub struct Parents(HashMap<String, Option<Project>>);
impl Parents {
    pub fn resolve(&mut self, db: &Connection, parent: &str) -> Result<Option<Project>> {
        let mut chain = Vec::new();
        let mut seen = HashSet::new();
        let mut id = parent.to_string();
        let mut result = loop {
            if id.is_empty() || !seen.insert(id.clone()) {
                break None;
            }
            if let Some(cached) = self.0.get(&id) {
                break cached.clone();
            }
            let row = db.prepare_cached(
                "select u.project_key, u.project_label, u.project_aliases_json, u.cwd,
                 u.git_repository_url, u.git_branch, u.parent_thread_id from usage_records u
                 join ledger_sources s on s.source_key=u.file_key
                 join ledger_generations g on g.source_id=s.source_id and g.status='trusted'
                 where u.session_id=? and u.git_repository_url!='' order by u.file_key desc, u.record_index desc
                 limit 1",
            )?
        .query_row([&id],|r|Ok((r.get(0)?,r.get(1)?,r.get::<_,String>(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get::<_,String>(6)?))).optional()?;
            let Some((key, label, aliases, cwd, repository, branch, next)) = row else {
                self.0.insert(id, None);
                break None;
            };
            chain.push((
                id,
                Project {
                    key,
                    label,
                    aliases: serde_json::from_str(&aliases)?,
                    cwd,
                    repository,
                    branch,
                },
            ));
            id = next;
        };
        for (id, project) in chain.into_iter().rev() {
            result = Some(match &result {
                Some(p) => project.inherit(p),
                None => project,
            });
            self.0.insert(id, result.clone());
        }
        Ok(result)
    }
}
