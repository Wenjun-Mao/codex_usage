use crate::{
    rows,
    session::{Context, Output, Session},
};
use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Component, Path, PathBuf},
};

pub const WINDOW: u64 = 64 * 1024;
pub const SLICE: u64 = 16 * 1024 * 1024;

mod interrupted;

#[cfg(unix)]
pub fn open_file(home: &Path, path: &Path) -> Result<File> {
    use std::{
        ffi::CString,
        os::{
            fd::{AsRawFd, FromRawFd},
            unix::ffi::OsStrExt,
        },
    };
    let mut parts = path.strip_prefix(home)?.components().peekable();
    let mut anchor = File::open(home)?;
    while let Some(part) = parts.next() {
        let Component::Normal(name) = part else {
            anyhow::bail!("unsafe signal path")
        };
        let name = CString::new(name.as_bytes())?;
        let mut flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK;
        if parts.peek().is_some() {
            flags |= libc::O_DIRECTORY;
        }
        // SAFETY: each component is a single NUL-terminated name. The parent
        // fd remains live during openat and a successful fd is owned once.
        anchor = unsafe {
            let fd = libc::openat(anchor.as_raw_fd(), name.as_ptr(), flags);
            if fd < 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            File::from_raw_fd(fd)
        };
    }
    ensure!(anchor.metadata()?.is_file(), "invalid signal source");
    Ok(anchor)
}

#[cfg(windows)]
pub fn open_file(home: &Path, path: &Path) -> Result<File> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
    };
    let relative = path
        .strip_prefix(home)
        .context("signal source outside home")?;
    let mut current = home.to_owned();
    for part in relative.components() {
        ensure!(matches!(part, Component::Normal(_)), "unsafe signal path");
        current.push(part);
        ensure!(
            current.symlink_metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "signal source is a symlink"
        );
    }
    ensure!(path.metadata()?.is_file(), "signal source is not a file");
    let mut options = File::options();
    options.read(true);
    options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    let file = options.open(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
        "invalid signal source"
    );
    Ok(file)
}

#[derive(Clone, PartialEq, Debug)]
pub struct Source {
    pub generation: i64,
    pub key: String,
    pub path: PathBuf,
    pub records: i64,
    pub size: u64,
    pub head: String,
    pub boundary: String,
    pub device: u64,
    pub inode: u64,
    pub missing: bool,
}

#[derive(Debug, Default, Serialize, Deserialize, Clone)]
pub struct Cursor {
    pub byte_offset: u64,
    pub next_record_index: i64,
    pub next_candidate_index: i64,
    pub source_device: u64,
    pub source_inode: u64,
    pub head_sha256: String,
    pub boundary_sha256: String,
    pub session_id: String,
    pub state_json: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replay: Option<String>,
}

#[derive(Default, Serialize)]
pub struct Stats {
    pub changed: bool,
    pub source_opens: u64,
    pub source_bytes: u64,
    pub sources: u64,
}

#[derive(Debug, PartialEq)]
pub(crate) struct Stamp {
    device: u64,
    inode: u64,
    pub(crate) size: u64,
    mtime: std::time::SystemTime,
    #[cfg(unix)]
    ctime: (i64, i64),
}

#[derive(Debug)]
pub(super) struct SourceGrew;

impl std::fmt::Display for SourceGrew {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("signal source grew during read")
    }
}

impl std::error::Error for SourceGrew {}

impl Stamp {
    fn unchanged(&self, now: Self) -> Result<()> {
        if now.device == self.device && now.inode == self.inode && now.size > self.size {
            return Err(SourceGrew.into());
        }
        ensure!(*self == now, "signal source changed during read");
        Ok(())
    }
}

pub(crate) fn stamp(file: &File) -> Result<Stamp> {
    let meta = file.metadata()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(Stamp {
            device: meta.dev(),
            inode: meta.ino(),
            size: meta.len(),
            mtime: meta.modified()?,
            ctime: (meta.ctime(), meta.ctime_nsec()),
        })
    }
    #[cfg(windows)]
    {
        let (device, inode) = usage_profile::windows::file_id(file)?;
        Ok(Stamp {
            device,
            inode,
            size: meta.len(),
            mtime: meta.modified()?,
        })
    }
}

fn read_at(file: &mut File, offset: u64, n: u64, stats: &mut Stats) -> Result<Vec<u8>> {
    file.seek(SeekFrom::Start(offset))?;
    let mut buffer = Vec::with_capacity(n as usize);
    let result = file.take(n).read_to_end(&mut buffer);
    stats.source_bytes += buffer.len() as u64;
    result?;
    ensure!(buffer.len() == n as usize, "short signal read");
    Ok(buffer)
}

fn hashes(file: &mut File, end: u64, stats: &mut Stats) -> Result<(String, String)> {
    let n = WINDOW.min(end);
    let head = hex::encode(Sha256::digest(read_at(file, 0, n, stats)?));
    let tail = hex::encode(Sha256::digest(read_at(file, end - n, n, stats)?));
    Ok((head, tail))
}

pub struct Parsed {
    pub cursor: Cursor,
    pub output: Output,
    opened: Stamp,
}

impl Source {
    fn open(&self, home: &Path, stats: &mut Stats) -> Result<File> {
        ensure!(
            matches!(self.path.strip_prefix(home)?.components().next(),
            Some(Component::Normal(s)) if s=="sessions"||s=="archived_sessions"),
            "unowned signal path"
        );
        stats.source_opens += 1;
        open_file(home, &self.path)
    }

    fn verify(&self, file: &mut File, stats: &mut Stats) -> Result<Stamp> {
        let stamp = stamp(file)?;
        ensure!(
            stamp.size >= self.size && stamp.inode != 0,
            "generation truncated or unavailable"
        );
        ensure!(
            stamp.inode == self.inode && stamp.device == self.device,
            "generation identity changed"
        );
        let (head, boundary) = hashes(file, self.size, stats)?;
        ensure!(
            head == self.head && boundary == self.boundary,
            "generation guards changed"
        );
        Ok(stamp)
    }

    fn resume(&self, file: &mut File, cp: &Cursor, stats: &mut Stats) -> Result<Session> {
        ensure!(
            cp.byte_offset <= self.size
                && cp.source_device == self.device
                && cp.source_inode == self.inode
                && (0..=self.records).contains(&cp.next_record_index),
            "invalid signal checkpoint"
        );
        let (head, tail) = hashes(file, cp.byte_offset, stats)?;
        ensure!(
            head == cp.head_sha256 && tail == cp.boundary_sha256,
            "signal prefix changed"
        );
        let state = Session::restore(&cp.state_json).context("invalid parser state")?;
        ensure!(
            !cp.session_id.is_empty() && cp.session_id == state.task(),
            "invalid checkpoint task"
        );
        Ok(state)
    }

    pub fn read(
        &self,
        ctx: &Context,
        prior: Option<&Cursor>,
        stats: &mut Stats,
        limit: u64,
    ) -> Result<Parsed> {
        if self.missing {
            return Err(std::io::Error::from(std::io::ErrorKind::NotFound).into());
        }
        let mut file = self.open(&ctx.home, stats)?;
        let opened = self.verify(&mut file, stats)?;
        let (mut session, start, mut index) = if let Some(cp) = prior {
            let state = self.resume(&mut file, cp, stats)?;
            (state, cp.byte_offset, cp.next_record_index)
        } else {
            (Session::initial(&ctx.stem), 0, 0)
        };
        let n = (self.size - start).min(limit);
        let bytes = read_at(&mut file, start, n, stats)?;
        let mut output = Output::default();
        let end = start
            + rows::parse(
                &bytes,
                start + n == self.size,
                &mut session,
                ctx,
                &mut index,
                &mut output,
            )? as u64;
        ctx.opening.check(&session)?;
        let (head_sha256, boundary_sha256) = hashes(&mut file, end, stats)?;
        let cursor = Cursor {
            byte_offset: end,
            next_record_index: index,
            next_candidate_index: 0,
            source_device: opened.device,
            source_inode: opened.inode,
            head_sha256,
            boundary_sha256,
            session_id: session.task().into(),
            state_json: serde_json::to_string(&session)?,
            replay: None,
        };
        opened.unchanged(stamp(&file)?)?;
        Ok(Parsed {
            cursor,
            output,
            opened,
        })
    }

    // Called again inside the publication transaction against a fresh handle.
    pub fn recheck(&self, home: &Path, parsed: &Parsed, stats: &mut Stats) -> Result<()> {
        let mut file = self.open(home, stats)?;
        parsed.opened.unchanged(self.verify(&mut file, stats)?)?;
        parsed.opened.unchanged(stamp(&file)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn appending_never_publishes_a_racing_slice_and_bad_guards_are_not_retryable() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let home = dir.path();
        std::fs::create_dir(home.join("sessions"))?;
        let path = home.join("sessions/source.jsonl");
        let mut file = File::create_new(&path)?;
        file.write_all(b"{}\n")?;
        let opened = stamp(&file)?;
        let mut stats = Stats::default();
        let (head, boundary) = hashes(&mut file, opened.size, &mut stats)?;
        let source = Source {
            generation: 1,
            key: "test".into(),
            records: 1,
            path,
            size: opened.size,
            device: opened.device,
            inode: opened.inode,
            missing: false,
            head,
            boundary,
        };
        let parsed = Parsed {
            cursor: Cursor::default(),
            output: Output::default(),
            opened,
        };
        source.recheck(home, &parsed, &mut stats)?;
        file.write_all(b"{}\n")?;
        assert!(
            source
                .recheck(home, &parsed, &mut stats)
                .unwrap_err()
                .is::<SourceGrew>()
        );
        file.rewind()?;
        file.write_all(b"[]\n")?;
        assert!(
            !source
                .recheck(home, &parsed, &mut stats)
                .unwrap_err()
                .is::<SourceGrew>()
        );
        Ok(())
    }
}
