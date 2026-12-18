use crate::{
    model::{Observation, rollout},
    store,
};
use anyhow::{Result, ensure};
use rusqlite::{Connection, params};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

const END: u64 = 64 * 1024;
const BUDGET: u64 = 8 * 1024 * 1024;

struct Source {
    path: PathBuf,
    key: String,
    size: u64,
    mtime: i64,
    device: String,
    inode: String,
}

#[derive(PartialEq)]
struct Stamp {
    size: u64,
    mtime: i64,
    device: u64,
    inode: u64,
    #[cfg(unix)]
    changed: (i64, i64),
}

#[cfg(unix)]
fn stamp(file: &File) -> Result<Stamp> {
    use std::os::unix::fs::MetadataExt;
    let m = file.metadata()?;
    ensure!(m.is_file(), "not a rollout");
    Ok(Stamp {
        size: m.len(),
        mtime: m
            .mtime()
            .saturating_mul(1_000_000_000)
            .saturating_add(m.mtime_nsec()),
        device: m.dev(),
        inode: m.ino(),
        changed: (m.ctime(), m.ctime_nsec()),
    })
}

#[cfg(windows)]
fn stamp(file: &File) -> Result<Stamp> {
    let m = file.metadata()?;
    ensure!(m.is_file(), "not a rollout");
    let (device, inode) = usage_profile::windows::file_id(file)?;
    Ok(Stamp {
        size: m.len(),
        mtime: m
            .modified()?
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
            .try_into()?,
        device,
        inode,
    })
}

fn owned(path: &Path, home: &Path) -> Result<File> {
    ensure!(
        path.symlink_metadata()?.is_file() && path.canonicalize()?.starts_with(home),
        "unowned source"
    );
    let mut opts = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    Ok(opts.read(true).open(path)?)
}

fn matches_id(registered: &str, actual: u64) -> bool {
    matches!(registered, "" | "0") || registered == actual.to_string()
}

fn sample(source: &Source, home: &Path) -> Result<Vec<Observation>> {
    let mut file = owned(&source.path, home)?;
    let before = stamp(&file)?;
    ensure!(
        before.size == source.size
            && before.mtime == source.mtime
            && matches_id(&source.device, before.device)
            && matches_id(&source.inode, before.inode),
        "source changed"
    );
    let mut points = Vec::new();
    let size = source.size;
    if size <= 2 * END {
        read(&mut file, 0, size, size, &mut points)?;
    } else {
        read(&mut file, 0, END, size, &mut points)?;
        read(&mut file, size - END, END, size, &mut points)?;
    }
    ensure!(
        stamp(&file)? == before && stamp(&owned(&source.path, home)?)? == before,
        "source changed"
    );
    Ok(points)
}

fn read(
    file: &mut File,
    offset: u64,
    length: u64,
    size: u64,
    points: &mut Vec<Observation>,
) -> Result<()> {
    file.seek(SeekFrom::Start(offset))?;
    let mut bytes = vec![0; length as usize];
    file.read_exact(&mut bytes)?;
    let mut data = bytes.as_slice();
    // A valid-looking suffix is not a complete event. Don't spend an extra
    // byte outside the budget to decide whether a boundary happens to align.
    if offset > 0 {
        let Some(i) = data.iter().position(|&b| b == b'\n') else {
            return Ok(());
        };
        data = &data[i + 1..];
    }
    if offset + length < size {
        let Some(i) = data.iter().rposition(|&b| b == b'\n') else {
            return Ok(());
        };
        data = &data[..i];
    }
    const MARKER: &[u8] = br#""rate_limits""#;
    for line in data.split(|b| matches!(b, b'\n' | b'\r')) {
        if line.windows(MARKER.len()).any(|w| w == MARKER)
            && let Ok(event) = serde_json::from_slice(line)
        {
            points.extend(rollout(&event));
        }
    }
    Ok(())
}

pub fn recover(db: &Connection, home: &Path) -> Result<()> {
    let mut stmt = db.prepare(
        "select s.path,s.source_key,s.size_bytes,s.mtime_ns,s.source_device,s.source_inode
         from ledger_sources s left join quota_recovery r using(source_key)
         where r.source_key is null or r.size_bytes!=s.size_bytes or r.mtime_ns!=s.mtime_ns
           or r.source_device!=s.source_device or r.source_inode!=s.source_inode
         order by s.mtime_ns desc,s.source_key",
    )?;
    let pending = stmt.query_map([], |r| {
        Ok(Source {
            path: PathBuf::from(r.get::<_, String>(0)?),
            key: r.get(1)?,
            size: u64::try_from(r.get::<_, i64>(2)?).map_err(|_| rusqlite::Error::InvalidQuery)?,
            mtime: r.get(3)?,
            device: r.get(4)?,
            inode: r.get(5)?,
        })
    })?;
    // Finish selection before changing the joined receipt table.
    let mut remaining = BUDGET;
    let mut work = Vec::new();
    for row in pending {
        let source = row?;
        let bytes = source.size.min(2 * END);
        if bytes > remaining {
            break;
        }
        remaining -= bytes;
        work.push((source, bytes));
    }
    if work.is_empty() {
        return Ok(());
    }
    let root = fs::canonicalize(home).ok();
    let mut save = db.prepare("insert or replace into quota_recovery values (?,?,?,?,?,?,?,?)")?;
    for (s, bytes) in work {
        let result = root.as_ref().and_then(|path| sample(&s, path).ok());
        let status = if result.is_some() {
            "complete"
        } else {
            "unavailable"
        };
        let points = result.unwrap_or_default();
        let count = points.len();
        store::recovered(db, &s.key, points)?;
        save.execute(params![
            s.key,
            i64::try_from(s.size)?,
            s.mtime,
            status,
            i64::try_from(bytes)?,
            i64::try_from(count)?,
            s.device,
            s.inode
        ])?;
    }
    Ok(())
}
