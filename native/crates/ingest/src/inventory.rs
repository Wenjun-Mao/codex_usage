use anyhow::{Result, ensure};
use regex::Regex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::{
    fs::{self, File},
    io::{Cursor, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock},
};
use walkdir::WalkDir;

pub const WINDOW: u64 = 64 * 1024;
pub fn sha(input: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(input))
}

const UUID: &str = r"[0-9a-fA-F]{8}(?:-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}";
pub fn uuid(value: &str) -> bool {
    static PATTERN: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!("^{UUID}$")).unwrap());
    PATTERN.is_match(value)
}
#[derive(Clone, Debug)]
pub struct Physical {
    pub logical: String,
    pub physical: String,
}
impl Physical {
    pub fn parse(path: &Path) -> Option<Self> {
        static NAME: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(&format!(
                r"^rollout-\d{{4}}-\d\d-\d\dT\d\d-\d\d-\d\d-({UUID})(?:_({UUID}))?\.jsonl$"
            ))
            .unwrap()
        });
        let c = NAME.captures(path.file_name()?.to_str()?)?;
        Some(Self {
            logical: c[1].to_ascii_lowercase(),
            physical: c.get(2).map_or(&c[1], |s| s.as_str()).to_ascii_lowercase(),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp {
    pub device: u64,
    pub inode: u64,
    pub size: u64,
    pub mtime: i64,
    pub ctime: i64,
}
impl Stamp {
    #[cfg(unix)]
    fn read(m: &fs::Metadata) -> Self {
        use std::os::unix::fs::MetadataExt;
        Self {
            device: m.dev(),
            inode: m.ino(),
            size: m.len(),
            mtime: m
                .mtime()
                .saturating_mul(1_000_000_000)
                .saturating_add(m.mtime_nsec()),
            ctime: m
                .ctime()
                .saturating_mul(1_000_000_000)
                .saturating_add(m.ctime_nsec()),
        }
    }
    #[cfg(windows)]
    fn file(file: &File) -> Result<Self> {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        let meta = file.metadata()?;
        ensure!(
            meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "rollout is a reparse point"
        );
        let (device, inode) = usage_profile::windows::file_id(file)?;
        let mtime: chrono::DateTime<chrono::Utc> = meta.modified()?.into();
        let mtime = mtime
            .timestamp_nanos_opt()
            .ok_or_else(|| anyhow::anyhow!("invalid rollout time"))?;
        Ok(Self {
            device,
            inode,
            size: meta.len(),
            mtime,
            ctime: mtime,
        })
    }
    #[cfg(unix)]
    fn file(file: &File) -> Result<Self> {
        Ok(Self::read(&file.metadata()?))
    }
    pub(crate) fn path(_path: &Path, m: &fs::Metadata) -> Result<Self> {
        ensure!(m.is_file(), "not a regular rollout");
        #[cfg(unix)]
        return Ok(Self::read(m));
        #[cfg(windows)]
        return Self::file(&open_regular(_path)?);
    }
}

fn open_regular(path: &Path) -> Result<File> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    ensure!(file.metadata()?.is_file(), "not a regular rollout");
    Ok(file)
}

/// A verified stamp mismatch, distinct from a failed metadata read.
#[derive(Debug)]
pub struct SourceChanged;

impl std::fmt::Display for SourceChanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("source changed during capture")
    }
}
impl std::error::Error for SourceChanged {}

#[derive(Debug, Clone)]
pub struct Source {
    pub path: PathBuf,
    pub dir: PathBuf,
    pub project_root: PathBuf,
    pub storage: &'static str,
    pub stamp: Stamp,
    pub id: Option<Physical>,
    // A bounded, verified archive leaf retains the original ledger path
    // and byte coordinates, never a temporary plaintext rollout.
    pub compressed: Option<(Stamp, Arc<[u8]>)>,
}

pub enum Input {
    Plain(File),
    Decoded(Cursor<Arc<[u8]>>),
}

impl Input {
    // Used serially. Seek explicitly before reading from either descriptor.
    pub fn duplicate(&self) -> Result<Self> {
        Ok(match self {
            Self::Plain(file) => Self::Plain(file.try_clone()?),
            Self::Decoded(cursor) => Self::Decoded(cursor.clone()),
        })
    }

    pub fn windows(&mut self, offset: u64, bytes: &mut u64) -> Result<Windows> {
        let width = offset.min(WINDOW);
        let head = read_at(self, 0, width, bytes)?;
        let tail = if offset <= WINDOW {
            head.clone()
        } else {
            read_at(self, offset - width, width, bytes)?
        };
        Ok(Windows { head, tail })
    }
}

impl Read for Input {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Self::Plain(f) => f.read(buf),
            Self::Decoded(f) => f.read(buf),
        }
    }
}

impl Seek for Input {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        match self {
            Self::Plain(f) => f.seek(pos),
            Self::Decoded(f) => f.seek(pos),
        }
    }
}

#[derive(Debug, PartialEq, Eq, Clone, Serialize, Deserialize)]
pub struct Guards {
    pub offset: u64,
    pub head: String,
    pub tail: String,
}
pub struct Windows {
    pub head: Vec<u8>,
    pub tail: Vec<u8>,
}
impl Windows {
    pub fn guards(&self, offset: u64) -> Guards {
        Guards {
            offset,
            head: sha(&self.head),
            tail: sha(&self.tail),
        }
    }
}

pub fn fallback_key(name: &str) -> String {
    let path = name.replace('\\', "/");
    #[cfg(windows)]
    let path = path.to_lowercase();
    format!("codex-usage:fallback:path:{}", sha(path))
}

impl Source {
    pub fn name(&self) -> &str {
        self.path.to_str().expect("validated rollout path")
    }
    pub fn stem(&self) -> &str {
        self.path.file_stem().unwrap().to_str().unwrap()
    }
    pub fn fallback(&self) -> String {
        fallback_key(self.name())
    }
    pub fn file(&self) -> Result<File> {
        ensure!(self.compressed.is_none(), SourceChanged);
        let f = open_regular(&self.path)?;
        ensure!(Stamp::file(&f)? == self.stamp, SourceChanged);
        self.stable()?;
        Ok(f)
    }
    pub fn open(&self) -> Result<Input> {
        if let Some((_, data)) = &self.compressed {
            self.stable()?;
            return Ok(Input::Decoded(Cursor::new(data.clone())));
        }
        self.file().map(Input::Plain)
    }
    pub fn check(&self, f: &Input) -> Result<()> {
        if let Input::Plain(file) = f {
            ensure!(Stamp::file(file)? == self.stamp, SourceChanged);
        }
        self.stable()
    }
    pub fn stable(&self) -> Result<()> {
        if let Some((stamp, _)) = self.compressed.as_ref() {
            let zst = self.path.with_extension("jsonl.zst");
            ensure!(
                self.path
                    .symlink_metadata()
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
                    && Stamp::path(&zst, &zst.symlink_metadata()?)? == *stamp,
                SourceChanged
            );
            return Ok(());
        }
        let m = self.path.symlink_metadata()?;
        ensure!(Stamp::path(&self.path, &m)? == self.stamp, SourceChanged);
        Ok(())
    }
    pub fn windows(&self, offset: u64, bytes: &mut u64) -> Result<Windows> {
        ensure!(offset <= self.stamp.size, "shorter_than_retained_prefix");
        let mut f = self.open()?;
        let windows = f.windows(offset, bytes)?;
        self.check(&f)?;
        Ok(windows)
    }
}
pub fn read_at(f: &mut Input, offset: u64, width: u64, bytes: &mut u64) -> Result<Vec<u8>> {
    f.seek(SeekFrom::Start(offset))?;
    let mut buf = Vec::with_capacity(width as usize);
    let mut reader = f.take(width);
    let result = reader.read_to_end(&mut buf);
    *bytes += width - reader.limit();
    result?;
    ensure!(buf.len() as u64 == width, "source truncated");
    Ok(buf)
}

#[derive(Default)]
pub struct Inventory {
    pub files: Vec<Source>,
    pub by_id: HashMap<String, Vec<usize>>,
}
impl Inventory {
    pub fn load(home: &Path, project_root: &Path) -> Result<Self> {
        let home = std::path::absolute(home)?;
        let mut inv = Self::default();
        for (folder, storage) in [("sessions", "active"), ("archived_sessions", "archived")] {
            let dir = home.join(folder);
            if !dir.try_exists()? {
                continue;
            }
            ensure!(
                dir.symlink_metadata()?.is_dir(),
                "unowned rollout directory"
            );
            for item in WalkDir::new(&dir).follow_links(false) {
                let item = item?;
                let path = item.into_path();
                if path.extension().is_none_or(|e| e != "jsonl") {
                    continue;
                }
                let meta = path.symlink_metadata()?;
                if !meta.is_file() {
                    continue;
                }
                ensure!(path.to_str().is_some(), "rollout path is not UTF-8");
                let id = Physical::parse(&path);
                let stamp = Stamp::path(&path, &meta)?;
                inv.files.push(Source {
                    path,
                    dir: dir.clone(),
                    project_root: project_root.to_owned(),
                    storage,
                    id,
                    stamp,
                    compressed: None,
                });
            }
        }
        inv.files.sort_by(|a, b| a.path.cmp(&b.path));
        for (index, s) in inv.files.iter().enumerate() {
            if let Some(id) = &s.id {
                inv.by_id
                    .entry(id.physical.clone())
                    .or_default()
                    .push(index);
            }
        }
        Ok(inv)
    }
    pub fn has(&self, id: &str) -> bool {
        self.by_id.contains_key(&id.to_ascii_lowercase())
    }
}
