use crate::{
    cache,
    metadata::{self, Metadata},
    scan::Diagnostic,
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};
use walkdir::WalkDir;

pub(crate) fn canonical(path: &Path) -> io::Result<PathBuf> {
    #[cfg(windows)]
    return dunce::canonicalize(path);
    #[cfg(not(windows))]
    path.canonicalize()
}

pub(crate) fn alias(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes()
            & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
            != 0
    }
    #[cfg(not(windows))]
    meta.is_symlink()
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct Stamp {
    pub size: u64,
    pub mtime: i64,
    pub device: u64,
    pub inode: u64,
    pub change: (i64, i64),
}

#[cfg(windows)]
use usage_profile::windows::file_id;

impl Stamp {
    fn read(metadata: &fs::Metadata, _handle: Option<&File>) -> io::Result<Self> {
        if !metadata.is_file() || alias(metadata) {
            return Err(io::Error::other("Not a regular file"));
        }
        #[cfg(unix)]
        let (device, inode, change) = {
            use std::os::unix::fs::MetadataExt;
            (
                metadata.dev(),
                metadata.ino(),
                (metadata.ctime(), metadata.ctime_nsec()),
            )
        };
        #[cfg(windows)]
        let (device, inode, change) = {
            let (dev, ino) = _handle.map(file_id).transpose()?.unwrap_or_default();
            (dev, ino, (0, 0))
        };
        #[cfg(not(any(unix, windows)))]
        let (device, inode, change) = (0, 0, (0, 0));
        let mtime: chrono::DateTime<chrono::Utc> = metadata.modified()?.into();
        Ok(Self {
            size: metadata.len(),
            mtime: mtime
                .timestamp_nanos_opt()
                .ok_or_else(|| io::Error::other("Invalid file time"))?,
            device,
            inode,
            change,
        })
    }

    pub fn identified(&self) -> bool {
        self.device != 0 && self.inode != 0
    }

    fn path(path: &Path) -> io::Result<Self> {
        let metadata = fs::symlink_metadata(path)?;
        #[cfg(windows)]
        let handle = open_regular(path).ok();
        #[cfg(not(windows))]
        let handle = None;
        Self::read(&metadata, handle.as_ref())
    }
}

#[derive(Debug)]
pub(crate) struct Source {
    pub path: PathBuf,
    pub active: bool,
    pub stamp: Stamp,
}

impl Source {
    pub fn open(&self) -> io::Result<File> {
        let file = open_regular(&self.path)?;
        if Stamp::read(&file.metadata()?, Some(&file))? != self.stamp {
            return Err(io::Error::other("Source changed before reading"));
        }
        Ok(file)
    }

    pub fn verify(&self) -> Result<()> {
        ensure!(
            Stamp::path(&self.path)? == self.stamp,
            "Source changed during analysis"
        );
        Ok(())
    }
}

pub(crate) fn open_regular(path: &Path) -> io::Result<File> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(io::Error::other("Not a regular file"));
    }
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = opts.open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || alias(&meta) {
        return Err(io::Error::other("Not a regular file"));
    }
    Ok(file)
}

#[derive(Debug)]
pub(crate) struct Entry {
    pub source: Source,
    pub meta: Metadata,
    pub diagnostic: Option<Diagnostic>,
}

pub(crate) struct Inventory {
    pub roots: Vec<(PathBuf, bool)>,
    pub files: Vec<Entry>,
    pub titles: HashMap<String, String>,
}

pub(crate) enum Mode {
    Snapshot,
    Cli,
    Job,
}

pub(crate) fn load(home: &Path, cancel: &AtomicBool, mode: Mode) -> Result<Inventory> {
    let mut roots = Vec::new();
    let mut sources = Vec::new();
    let mut total = 0u64;
    for (name, active) in [("archived_sessions", false), ("sessions", true)] {
        let path = home.join(name);
        match fs::symlink_metadata(&path) {
            Ok(m) if !m.is_dir() || alias(&m) => continue,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
            _ => {}
        }
        let walk = WalkDir::new(&path).follow_root_links(false).into_iter();
        #[cfg(windows)]
        let walk = walk.filter_entry(|entry| !entry.metadata().is_ok_and(|m| alias(&m)));
        for candidate in walk {
            crate::check(cancel)?;
            let entry = candidate?;
            if !entry.file_type().is_file() || entry.path().extension().is_none_or(|e| e != "jsonl")
            {
                continue;
            }
            let path = entry.into_path();
            ensure!(path.to_str().is_some(), "Unsupported session path");
            let stamp = Stamp::path(&path)?;
            total = total
                .checked_add(stamp.size)
                .ok_or_else(|| anyhow::anyhow!("Storage size overflow"))?;
            sources.push(Source {
                path,
                active,
                stamp,
            });
        }
        roots.push((path, active));
    }
    ensure!(!roots.is_empty(), "No Codex sessions directory found");
    sources.sort_by(|a, b| a.path.cmp(&b.path));
    let records = match cache::refresh(home, &sources, cancel) {
        Ok(records) => records,
        Err(e) if !matches!(mode, Mode::Snapshot) => return Err(e),
        Err(_) => {
            let mut records = Vec::new();
            for s in &sources {
                crate::check(cancel)?;
                records.push((metadata::inspect(s), None));
            }
            records
        }
    };
    let files: Vec<_> = sources
        .into_iter()
        .zip(records)
        .map(|(source, (meta, diagnostic))| Entry {
            source,
            meta,
            diagnostic,
        })
        .collect();
    let titles = if matches!(mode, Mode::Job) || files.is_empty() {
        HashMap::new()
    } else {
        let ids = files
            .iter()
            .filter(|file| !file.meta.child)
            .map(|file| file.meta.id.as_str())
            .collect();
        metadata::titles(home, cancel, &ids)?
    };
    Ok(Inventory {
        roots,
        files,
        titles,
    })
}
