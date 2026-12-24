//! Artifacts nominate a task, never a count. Match each physical page to
//! exactly one retained generation and one regular file under the admitted
//! roots. A move between roots or compression does not rename the page.
use crate::images::artifacts;
use anyhow::Result;
use rusqlite::Connection;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};
use walkdir::WalkDir;

#[derive(Default)]
pub(super) struct Task {
    pub names: Vec<String>,
    pub latest: Option<SystemTime>,
    pub pages: Vec<Page>,
}

pub(super) enum Candidate {
    Ready { generation: i64, path: PathBuf },
    Waiting,
    Blocked(&'static str),
}

pub(super) struct Page {
    pub candidate: Candidate,
    pub fingerprint: String,
    pub identity: String,
    pub artifact_stamp: String,
}

impl Page {
    // Ingest owns later appends. For a checked page the same occurrence
    // stays checked, even when another page is still unavailable.
    pub fn key(&self, reason: &str) -> &str {
        match reason {
            "" => &self.identity,
            "invalid_artifact" => &self.artifact_stamp,
            _ => &self.fingerprint,
        }
    }
}

pub(super) fn discover(home: &Path) -> Result<BTreeMap<String, Task>> {
    let root = home.join("generated_images");
    let mut found = BTreeMap::new();
    if !root.try_exists()? || !root.symlink_metadata()?.is_dir() {
        return Ok(found);
    }
    for dir in fs::read_dir(&root)? {
        let dir = dir?;
        let id = dir.file_name().to_string_lossy().into_owned();
        if !artifacts::TASK.is_match(&id) || !dir.file_type()?.is_dir() {
            continue;
        }
        let mut task = Task::default();
        for file in fs::read_dir(dir.path())? {
            let file = file?;
            let name = file.file_name().to_string_lossy().into_owned();
            if !artifacts::basename(&name) || !file.file_type()?.is_file() {
                continue;
            }
            task.names.push(name);
            task.latest = task
                .latest
                .max(file.metadata().and_then(|m| m.modified()).ok());
        }
        if !task.names.is_empty() {
            task.names.sort();
            found.insert(id, task);
        }
    }
    Ok(found)
}

fn plain(path: &Path) -> PathBuf {
    if path.extension().is_some_and(|ext| ext == "zst") {
        path.with_extension("")
    } else {
        path.to_owned()
    }
}

// A paginated name ends in <logical>_<physical>. The second UUID
// identifies a page, not a second task with a claim to the same events.
fn page_id(path: &Path) -> Option<(&str, &str)> {
    let stem = path.file_name()?.to_str()?.strip_suffix(".jsonl")?;
    let suffix = |s: &str| s.len().checked_sub(36);
    let end = suffix(stem)?;
    let last = stem.get(end..)?;
    if !artifacts::TASK.is_match(last) {
        return None;
    }
    if let Some(prefix) = stem[..end].strip_suffix('_') {
        let task = prefix.get(suffix(prefix)?..)?;
        return artifacts::TASK.is_match(task).then_some((task, last));
    }
    Some((last, last))
}

#[derive(Default)]
struct Matches {
    files: Vec<PathBuf>,
    trusted: Vec<Binding>,
}

struct Binding {
    generation: i64,
    path: PathBuf,
    valid: bool,
    identity: String,
    extent: String,
}

type Index = BTreeMap<String, BTreeMap<String, Matches>>;

fn inventory(home: &Path, index: &mut Index) -> Result<()> {
    for root in ["sessions", "archived_sessions"] {
        let root = home.join(root);
        if !root.try_exists()? || !root.symlink_metadata()?.is_dir() {
            continue;
        }
        for entry in WalkDir::new(root)
            .follow_root_links(false)
            .follow_links(false)
        {
            let entry = entry?;
            if !entry.file_type().is_file() {
                continue;
            }
            let path = entry.path();
            let name = plain(path);
            if let Some((task, page)) = page_id(&name)
                && let Some(pages) = index.get_mut(task)
            {
                pages
                    .entry(page.into())
                    .or_default()
                    .files
                    .push(path.into());
            }
        }
    }
    Ok(())
}

fn bind(db: &Connection, home: &Path, index: &mut Index) -> Result<()> {
    let mut query = db.prepare_cached(
        "SELECT s.path,g.generation_id,p.session_id,
            coalesce(p.byte_offset=g.captured_size AND p.head_sha256=g.head_sha256
                AND p.boundary_sha256=g.boundary_sha256 AND p.next_record_index=g.record_count
                AND p.source_device=s.source_device AND p.source_inode=s.source_inode
                AND f.session_id=p.session_id AND f.path=s.path AND (s.is_stale=0
                    OR s.stale_reason='paginated_history_opening_counter_unavailable'),0),
            s.source_device,s.source_inode,g.captured_size,g.head_sha256,g.boundary_sha256
         FROM ledger_generations g JOIN ledger_sources s USING(source_id)
         LEFT JOIN parser_checkpoints p ON p.file_key=s.source_key
         LEFT JOIN files f ON f.file_key=s.source_key WHERE g.status='trusted'",
    )?;
    let mut rows = query.query([])?;
    while let Some(row) = rows.next()? {
        let path = PathBuf::from(row.get::<_, String>(0)?);
        let Some((task, page)) = page_id(&path) else {
            continue;
        };
        let Some(pages) = index.get_mut(task) else {
            continue;
        };
        let generation = row.get(1)?;
        let valid = (path.starts_with(home.join("sessions"))
            || path.starts_with(home.join("archived_sessions")))
            && row.get::<_, Option<String>>(2)?.as_deref() == Some(task)
            && row.get::<_, bool>(3)?;
        let identity = format!(
            "{generation}:{}:{}",
            row.get_ref(4)?.as_str()?,
            row.get_ref(5)?.as_str()?
        );
        let extent = format!(
            "{}:{}:{}",
            row.get::<_, i64>(6)?,
            row.get_ref(7)?.as_str()?,
            row.get_ref(8)?.as_str()?
        );
        pages.entry(page.into()).or_default().trusted.push(Binding {
            generation,
            path,
            valid,
            identity,
            extent,
        });
    }
    Ok(())
}

fn file_stamp(path: &Path) -> String {
    let Ok(meta) = path.symlink_metadata() else {
        return String::new();
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        format!(
            "{}:{}:{}:{}:{}",
            meta.dev(),
            meta.ino(),
            meta.len(),
            meta.ctime(),
            meta.ctime_nsec()
        )
    }
    #[cfg(windows)]
    {
        format!("{}:{:?}:{:?}", meta.len(), meta.created(), meta.modified())
    }
}

impl Matches {
    fn resolve(self, task: &Task, page: &str) -> Page {
        let mut identity = Sha256::new_with_prefix(page);
        let mut stamp = String::new();
        let candidate = match (&self.files[..], &self.trusted[..]) {
            ([], _) => Candidate::Blocked("missing"),
            ([path], []) if path.extension().is_some_and(|e| e == "jsonl") => Candidate::Waiting,
            ([_], []) => Candidate::Blocked("untrusted"),
            ([path], [binding])
                if binding.valid && plain(path).file_name() == binding.path.file_name() =>
            {
                identity.update(binding.identity.as_bytes());
                identity.update(path.as_os_str().as_encoded_bytes());
                stamp = format!("{}:{}", binding.extent, file_stamp(path));
                Candidate::Ready {
                    generation: binding.generation,
                    path: path.clone(),
                }
            }
            ([_], [_]) => Candidate::Blocked("untrusted"),
            _ => Candidate::Blocked("ambiguous"),
        };
        let identity = hex::encode(identity.finalize());
        let reason = match candidate {
            Candidate::Blocked(reason) => reason,
            Candidate::Waiting => "pending",
            Candidate::Ready { .. } => "ready",
        };
        // A failed proof is terminal until the relevant input changes.
        // New artifacts must not interrupt an in-flight archive decoder.
        let fingerprint = hex::encode(Sha256::digest(format!("{identity}:{reason}:{stamp}")));
        let artifact_stamp = hex::encode(Sha256::digest(format!(
            "{page}:{}:{:?}",
            task.names.len(),
            task.latest
        )));
        Page {
            candidate,
            fingerprint,
            identity,
            artifact_stamp,
        }
    }
}

pub(super) fn attach(
    db: &Connection,
    home: &Path,
    tasks: &mut BTreeMap<String, Task>,
    completed: &std::collections::BTreeSet<String>,
) -> Result<()> {
    let mut index = tasks
        .keys()
        .filter(|id| !completed.contains(*id))
        .map(|id| (id.clone(), BTreeMap::new()))
        .collect::<Index>();
    if index.is_empty() {
        return Ok(());
    }
    inventory(home, &mut index)?;
    bind(db, home, &mut index)?;
    for (id, mut pages) in index {
        if pages.is_empty() {
            pages.insert(id.clone(), Matches::default());
        }
        let task = tasks.get_mut(&id).unwrap();
        task.pages = pages
            .into_iter()
            .map(|(page, m)| m.resolve(task, &page))
            .collect();
    }
    Ok(())
}
