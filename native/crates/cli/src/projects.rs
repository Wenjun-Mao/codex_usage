use crate::{fixture::Fixture, print_json, terminal};
use anyhow::Result;
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    io::Write,
    path::{Path, PathBuf},
};
use usage_query::Project;

fn repository(raw: &str) -> Option<String> {
    let valid = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    };
    let url = if let Some((owner, repo)) = raw.split_once('/')
        && valid(owner)
        && valid(repo)
    {
        format!("https://github.com/{raw}")
    } else if let Some((user, rest)) = raw.split_once('@')
        && !user.contains('/')
        && let Some((host, path)) = rest.split_once(':')
    {
        format!("https://{host}/{path}")
    } else {
        let url = url::Url::parse(raw).ok()?;
        if !matches!(url.scheme(), "git" | "https" | "http" | "ssh") {
            return None;
        }
        format!(
            "https://{}/{}",
            url.host_str()?,
            url.path().trim_start_matches('/')
        )
    };
    let cleaned = url.trim_end_matches('/').to_lowercase();
    Some(cleaned.strip_suffix(".git").unwrap_or(&cleaned).into())
}

// Resolve only fixture-local Git metadata. No Git subprocess or network.
fn checkout(path: &str, scratch: &Path) -> Option<(PathBuf, String)> {
    let path = Path::new(path);
    if !path.is_absolute() {
        return None;
    }
    let path = usage_profile::canonical(path).ok()?;
    for dir in path.ancestors().take_while(|p| p.starts_with(scratch)) {
        let marker = dir.join(".git");
        if !marker.exists() {
            continue;
        }
        let read = |p: &Path| -> Option<String> {
            let p = usage_profile::canonical(p).ok()?;
            let meta = p.metadata().ok()?;
            if !p.starts_with(scratch) || !meta.is_file() || meta.len() > 1024 * 1024 {
                return None;
            }
            std::fs::read_to_string(p).ok()
        };
        let git = if marker.is_dir() {
            marker
        } else {
            dir.join(read(&marker)?.trim().strip_prefix("gitdir:")?.trim())
        };
        let config = read(&git.join("config")).or_else(|| {
            read(
                &git.join(read(&git.join("commondir"))?.trim())
                    .join("config"),
            )
        })?;
        let mut origin = false;
        let mut key = None;
        for line in config.lines().map(str::trim) {
            if line.starts_with('[') {
                origin = line == r#"[remote "origin"]"#;
            } else if origin
                && let Some((k, v)) = line.split_once('=')
                && k.trim().eq_ignore_ascii_case("url")
            {
                if key.is_some() {
                    return None;
                }
                key = repository(v.trim().trim_matches('"'));
            }
        }
        return Some((path.clone(), key?));
    }
    None
}

pub fn normalize(input: &[String], fixture: &Fixture) -> Vec<String> {
    let mut seen = HashSet::new();
    input
        .iter()
        .map(|s| {
            let raw = s.trim();
            repository(raw)
                .or_else(|| checkout(raw, &fixture.scratch).map(|(_, key)| key))
                .unwrap_or_else(|| raw.replace('\\', "/").trim_end_matches('/').to_lowercase())
        })
        .filter(|k| !k.is_empty() && seen.insert(k.clone()))
        .collect()
}

#[derive(Default)]
pub struct Transitions {
    rows: Vec<Value>,
    sessions: HashMap<String, HashSet<String>>,
}

impl Transitions {
    /// Standalone reports disclose only moves represented by selected events.
    /// Use the exact same post-lineage visitor and alias test as summary JSON.
    pub fn for_selection(db: &Connection, s: &usage_query::Selection) -> Result<Vec<Value>> {
        let mut rules = Self::read(db, s.transitions)?;
        if !rules.rows.is_empty() {
            let prices = usage_account::price_book(db)?;
            usage_query::visit(db, s, &prices, |event| {
                rules.observe(event.task, event.project);
                Ok(())
            })?;
        }
        Ok(rules.selected())
    }

    pub fn read(db: &Connection, enabled: bool) -> Result<Self> {
        let mut data = Self::default();
        if enabled {
            let mut q=db.prepare("select source_key,source_label,target_key,target_label,effective_from,confidence,
                evidence_json,task_ids_json from ledger_transitions order by effective_from,source_key,target_key")?;
            let mut rows = q.query([])?;
            while let Some(row) = rows.next()? {
                let text = |i: usize| row.get::<_, String>(i);
                data.rows.push(json!({"source_key":text(0)?,"source_label":text(1)?,
                    "target_key":text(2)?,"target_label":text(3)?,"effective_from":text(4)?,
                    "confidence":row.get::<_,i64>(5)?,"evidence":serde_json::from_str::<Vec<String>>(&text(6)?)?,
                    "thread_ids":serde_json::from_str::<Vec<String>>(&text(7)?)?}));
            }
        }
        Ok(data)
    }

    pub fn observe(&mut self, task: &str, project: &Project) {
        if self.rows.is_empty() || task.is_empty() {
            return;
        }
        let keys = match self.sessions.get_mut(task) {
            Some(keys) => keys,
            None => self.sessions.entry(task.to_owned()).or_default(),
        };
        for k in std::iter::once(&project.key).chain(&project.aliases) {
            if !keys.contains(k) {
                keys.insert(k.clone());
            }
        }
    }

    pub fn selected(mut self) -> Vec<Value> {
        self.rows.retain(|rule| {
            let has_both = |keys: &HashSet<String>| {
                keys.contains(rule["source_key"].as_str().unwrap())
                    && keys.contains(rule["target_key"].as_str().unwrap())
            };
            let tasks = rule["thread_ids"].as_array().unwrap();
            if tasks.is_empty() {
                self.sessions.values().any(has_both)
            } else {
                tasks
                    .iter()
                    .filter_map(|id| self.sessions.get(id.as_str()?))
                    .any(has_both)
            }
        });
        self.rows
    }
}

pub fn suggest(
    db: &Connection,
    f: &Fixture,
    stats: &Value,
    json: bool,
    out: &mut dyn Write,
) -> Result<()> {
    let rules = Transitions::read(db, true)?.rows;
    if json {
        print_json(
            out,
            json!({"sessions_dirs":f.roots,"files_scanned":stats["files_current"],
            "observations_count":observation_count(db,f)?,"project_transitions":rules}),
        )?;
    } else {
        for rule in rules {
            writeln!(
                out,
                "{} -> {} @ {} {}",
                terminal(rule["source_label"].as_str().unwrap()),
                terminal(rule["target_label"].as_str().unwrap()),
                rule["effective_from"].as_str().unwrap(),
                rule["confidence"]
            )?;
        }
    }
    Ok(())
}

fn observation_count(db: &Connection, f: &Fixture) -> Result<usize> {
    // A verified path is an observation even without a preceding billable event.
    let mut seen = HashSet::new();
    let mut cache = HashMap::new();
    let mut record = |task: String, path: String, stamp: i64| {
        if let Some((path, key)) = cache
            .entry(path.clone())
            .or_insert_with(|| checkout(&path, &f.scratch))
        {
            seen.insert((task, path.clone(), key.clone(), stamp));
        }
    };
    let mut q = db.prepare(
        "select c.thread_id,c.raw_path,c.timestamp_us from transition_candidates c
        join ledger_sources s on c.file_key=s.source_key join ledger_generations g using(source_id)
        where g.status='trusted'",
    )?;
    let mut rows = q.query([])?;
    while let Some(r) = rows.next()? {
        record(r.get(0)?, r.get(1)?, r.get(2)?);
    }
    let state = f.home.join("state_5.sqlite");
    if state.is_file() {
        // Optional state database can be absent or from an unsupported release.
        let _ = state_observations(&state, record);
    }
    Ok(seen.len())
}

fn state_observations(path: &Path, mut record: impl FnMut(String, String, i64)) -> Result<()> {
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.execute_batch("pragma trusted_schema=off;pragma query_only=on")?;
    let columns = db
        .prepare("pragma table_info(threads)")?
        .query_map([], |r| r.get(1))?
        .collect::<rusqlite::Result<HashSet<String>>>()?;
    let times = ["updated_at_ms", "updated_at", "created_at_ms", "created_at"]
        .into_iter()
        .filter(|c| columns.contains(*c))
        .map(|c| format!("cast({c} as text)"))
        .collect::<Vec<_>>();
    if times.is_empty() {
        return Ok(());
    }
    let mut q = db.prepare(&format!(
        "select id,cwd,{} from threads where id<>'' and cwd is not null",
        times.join(",")
    ))?;
    let mut rows = q.query([])?;
    while let Some(row) = rows.next()? {
        for i in 2..2 + times.len() {
            let Some(text) = row.get::<_, Option<String>>(i)? else {
                continue;
            };
            let stamp = text
                .parse::<i64>()
                .ok()
                .and_then(|n| n.checked_mul(if n > 2_000_000_000 { 1_000 } else { 1_000_000 }))
                .or_else(|| {
                    chrono::DateTime::parse_from_rfc3339(&text)
                        .ok()
                        .map(|d| d.timestamp_micros())
                });
            if let Some(stamp) = stamp {
                record(row.get(0)?, row.get(1)?, stamp);
                break;
            }
        }
    }
    Ok(())
}
