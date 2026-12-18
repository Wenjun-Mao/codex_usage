use crate::private;
use anyhow::Result;
use notify::{Config, ErrorKind, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const MAX_HINTS: usize = 16_384;
const RETRY_DELAY: Duration = Duration::from_secs(60);

#[derive(Default, Clone)]
pub(crate) struct Dirty {
    paths: Arc<Mutex<HashSet<String>>>,
    overflow: Arc<AtomicBool>,
}

impl Dirty {
    fn observe(&self, event: Event) {
        if event.need_rescan() {
            self.overflow.store(true, Ordering::Release)
        }
        // Read-only opens from inventory or parsing aren't source changes.
        if matches!(event.kind, EventKind::Access(_)) {
            return;
        }
        let mut pending = self.paths.lock().unwrap();
        for path in event.paths {
            if !path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("jsonl"))
            {
                continue;
            }
            if pending.len() >= MAX_HINTS || path.to_str().is_none() {
                self.overflow.store(true, Ordering::Release);
                continue;
            }
            pending.insert(path.into_os_string().into_string().unwrap());
        }
    }

    pub fn drain(&self) -> Vec<String> {
        let mut paths: Vec<_> = self.paths.lock().unwrap().drain().collect();
        paths.sort_by_cached_key(|p| (p.to_lowercase(), p.clone()));
        paths
    }

    pub fn len(&self) -> usize {
        self.paths.lock().unwrap().len()
    }
}

#[derive(PartialEq)]
struct Root {
    path: PathBuf,
    #[cfg(unix)]
    inode: u64,
    #[cfg(windows)]
    creation_time: u64,
}

fn roots(home: &Path) -> Vec<Root> {
    ["sessions", "archived_sessions"]
        .into_iter()
        .filter_map(|name| {
            let path = home.join(name);
            let meta = fs::symlink_metadata(&path).ok()?;
            (meta.is_dir() && !private::alias(&meta)).then(|| Root {
                path,
                #[cfg(unix)]
                inode: std::os::unix::fs::MetadataExt::ino(&meta),
                #[cfg(windows)]
                creation_time: std::os::windows::fs::MetadataExt::creation_time(&meta),
            })
        })
        .collect()
}

pub(crate) struct SessionWatch {
    watcher: Option<RecommendedWatcher>,
    retry_at: Option<Instant>,
    roots: Vec<Root>,
    failed: Arc<AtomicBool>,
}

impl SessionWatch {
    pub fn start(home: &Path, dirty: Dirty) -> Result<Self> {
        Self::initial(Self::attach(home, dirty))
    }

    fn initial(result: notify::Result<Self>) -> Result<Self> {
        match result {
            Ok(watch) => Ok(watch),
            // Hints only: the startup inventory remains authoritative, including
            // for capture-once. Do not abort it on an exhausted inotify quota.
            Err(error) if matches!(error.kind, ErrorKind::MaxFilesWatch) => {
                eprintln!("Session watch limit reached; continuing without hints until retry");
                Ok(Self {
                    watcher: None,
                    retry_at: Some(Instant::now() + RETRY_DELAY),
                    roots: vec![],
                    failed: Arc::default(),
                })
            }
            Err(error) => Err(error.into()),
        }
    }

    fn config() -> Config {
        Config::default().with_follow_symlinks(false)
    }

    fn attach(home: &Path, dirty: Dirty) -> notify::Result<Self> {
        let roots = roots(home);
        let failed = Arc::new(AtomicBool::new(false));
        let callback_flag = failed.clone();
        let mut watcher = RecommendedWatcher::new(
            move |result| match result {
                Ok(event) => dirty.observe(event),
                Err(_) => callback_flag.store(true, Ordering::Release),
            },
            Self::config(),
        )?;
        for root in &roots {
            watcher.watch(&root.path, RecursiveMode::Recursive)?;
        }
        Ok(Self {
            watcher: Some(watcher),
            retry_at: None,
            roots,
            failed,
        })
    }

    pub fn poll(&mut self, home: &Path, dirty: &Dirty) -> Option<&'static str> {
        if self.retry_at.is_none_or(|t| Instant::now() >= t)
            && (self.watcher.is_none()
                || self.failed.load(Ordering::Acquire)
                || self.roots != roots(home))
        {
            // Keep the old watch alive if a replacement can't yet be attached.
            if let Ok(new) = Self::attach(home, dirty.clone()) {
                *self = new;
                return Some("watcher-recovery");
            }
            self.retry_at = Some(Instant::now() + RETRY_DELAY);
        }
        dirty
            .overflow
            .swap(false, Ordering::AcqRel)
            .then_some("catch-up")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recursive_watches_do_not_follow_session_links() {
        assert!(!SessionWatch::config().follow_symlinks());
    }

    #[test]
    fn only_watch_quota_exhaustion_degrades_and_retries() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let home = tmp.path();
        fs::create_dir(home.join("sessions"))?;
        let dirty = Dirty::default();
        let failure = |kind| SessionWatch::initial(Err(notify::Error::new(kind)));
        assert!(failure(ErrorKind::PathNotFound).is_err());
        let mut watch = failure(ErrorKind::MaxFilesWatch)?;
        assert_eq!(watch.poll(home, &dirty), None);
        assert!(watch.watcher.is_none());
        dirty.overflow.store(true, Ordering::Release);
        assert_eq!(watch.poll(home, &dirty), Some("catch-up"));
        watch.retry_at = Some(Instant::now());
        assert_eq!(watch.poll(home, &dirty), Some("watcher-recovery"));
        assert!(watch.watcher.is_some());
        assert_eq!(watch.poll(home, &dirty), None);
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn inotify_ignores_linked_subtrees_before_and_after_attach() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let home = tmp.path();
        let sessions = home.join("sessions");
        let sibling = home.join("sibling");
        fs::create_dir_all(sessions.join("real"))?;
        fs::create_dir_all(sibling.join("nested"))?;
        std::os::unix::fs::symlink(&sibling, sessions.join("before"))?;
        let dirty = Dirty::default();
        let _watch = SessionWatch::attach(home, dirty.clone())?;
        std::os::unix::fs::symlink(&sibling, sessions.join("after"))?;
        fs::write(sibling.join("nested/other.jsonl"), b"{}")?;
        // The in-tree write follows the other write in the same inotify queue.
        let control = sessions.join("real/owned.jsonl");
        fs::write(&control, b"{}")?;
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut seen = HashSet::new();
        while Instant::now() < deadline {
            seen.extend(dirty.drain());
            if seen.contains(control.to_str().unwrap()) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            seen,
            HashSet::from([control.to_string_lossy().into_owned()])
        );
        Ok(())
    }
}
