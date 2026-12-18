//! Declared identities only. A session-supplied cwd is not authority to inspect
//! a checkout, invoke git, read credentials, or follow a worktree pointer.
use serde::{Deserialize, Serialize};
use url::Url;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Project {
    pub key: String,
    pub label: String,
    pub aliases: Vec<String>,
}

pub fn fold(value: &str) -> String {
    value.to_lowercase().replace('ß', "ss").replace('ς', "σ")
}

fn clean(raw: &str) -> String {
    let key = fold(raw.trim_end_matches('/'));
    key.strip_suffix(".git").unwrap_or(&key).to_owned()
}

fn repo(value: &str) -> Option<String> {
    if let Some((user, rest)) = value.split_once('@')
        && !user.is_empty()
        && !user.contains('/')
        && let Some((host, path)) = rest.split_once(':')
        && !host.is_empty()
        && !host.contains(['/', '@'])
        && !path.is_empty()
    {
        let path = path.split(['?', '#']).next()?;
        return Some(clean(&format!("https://{host}/{path}")));
    }
    let url = Url::parse(value).ok()?;
    if !matches!(url.scheme(), "http" | "https" | "git" | "ssh") {
        return None;
    }
    Some(clean(&format!(
        "https://{}/{}",
        url.host_str()?,
        url.path().trim_start_matches('/')
    )))
}

pub fn normalize(value: &str) -> String {
    let value = value.trim();
    if value.matches('/').count() == 1
        && value.split('/').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
        })
    {
        return clean(&format!("https://github.com/{value}"));
    }
    let value = value.replace('\\', "/");
    repo(&value).unwrap_or_else(|| fold(value.trim_end_matches('/')))
}

pub fn resolve(id: &str, cwd: &str, repository: &str) -> Project {
    let cwd = cwd.replace('\\', "/");
    let cwd = cwd.trim_end_matches('/');
    let repository = repository.trim().replace('\\', "/");
    let recorded = repo(&repository).or_else(|| {
        (!repository.is_empty()
            && !repository.contains(['@', '?', '#'])
            && !repository.contains("://"))
        .then(|| clean(&repository))
    });
    let (raw, label) = if let Some(key) = recorded.as_deref().filter(|v| !v.is_empty()) {
        (key, key.rsplit('/').next().unwrap_or(key))
    } else if !cwd.is_empty() {
        (cwd, cwd.rsplit('/').next().unwrap_or(cwd))
    } else {
        (id, id)
    };
    let key = normalize(raw);
    let alias = normalize(cwd);
    let aliases = if !alias.is_empty() && alias != key {
        vec![alias]
    } else {
        vec![]
    };
    Project {
        key,
        label: label.to_owned(),
        aliases,
    }
}
