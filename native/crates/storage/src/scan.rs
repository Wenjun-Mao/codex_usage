use crate::{
    content::{Metrics, Row},
    inventory::Entry,
};
use anyhow::{Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    sync::atomic::AtomicBool,
};

const GUARD: u64 = 64 * 1024;

#[derive(Debug, Clone)]
pub(crate) struct Diagnostic {
    pub offset: u64,
    pub head: String,
    pub boundary: String,
    pub metrics: Metrics,
    // A matching checkpoint is reusable even if a terminated unknown row
    // prevents a positive amplification claim.
    pub current: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Outcome {
    Unchanged,
    Full,
    Fallback,
    Append,
}

pub(crate) struct Scanned {
    pub diagnostic: Diagnostic,
    pub outcome: Outcome,
    pub read: u64,
}

impl Entry {
    fn strategy(&self) -> Outcome {
        if self.source.stamp.identified()
            && let Some(d) = &self.diagnostic
        {
            if d.current {
                return Outcome::Unchanged;
            }
            if self.source.active && d.offset < self.source.stamp.size {
                return Outcome::Append;
            }
        }
        Outcome::Full
    }

    pub fn estimate(&self) -> u64 {
        if self.strategy() == Outcome::Append {
            self.source.stamp.size - self.diagnostic.as_ref().unwrap().offset
        } else {
            self.source.stamp.size
        }
    }
}

pub(crate) fn scan(entry: &Entry, cancel: &AtomicBool, failed: &AtomicBool) -> Result<Scanned> {
    crate::check(cancel)?;
    let mut outcome = entry.strategy();
    if outcome == Outcome::Unchanged {
        return Ok(Scanned {
            diagnostic: entry.diagnostic.clone().unwrap(),
            outcome,
            read: 0,
        });
    }
    let mut file = entry.source.open()?;
    let mut metrics = Metrics::default();
    let mut buf = vec![0u8; 128 * 1024];
    let mut read = 0;
    let mut offset = 0;
    if outcome == Outcome::Append {
        let old = entry.diagnostic.as_ref().unwrap();
        let (head, boundary) = guards(&mut file, &mut buf, old.offset, &mut read)?;
        if old.head == head && old.boundary == boundary {
            metrics = old.metrics.clone();
            offset = old.offset;
        } else {
            outcome = Outcome::Fallback;
            // The legacy summary accounts for the successful scan only.
            read = 0;
        }
    }
    file.seek(SeekFrom::Start(offset))?;
    let mut pos = offset;
    let mut row = Row::default();
    let size = entry.source.stamp.size;
    while pos < size {
        crate::check(cancel)?;
        ensure!(
            !failed.load(std::sync::atomic::Ordering::Relaxed),
            "Worker batch aborted"
        );
        let n = (size - pos).min(buf.len() as u64) as usize;
        file.read_exact(&mut buf[..n])?;
        read += n as u64;
        for part in buf[..n].split_inclusive(|b| *b == b'\n') {
            pos += part.len() as u64;
            let end = part.ends_with(b"\n");
            row.push(part, end, &mut metrics);
            if end {
                offset = pos;
            }
        }
    }
    // A final unterminated row belongs to the next scan, including its bytes.
    let (head, boundary) = guards(&mut file, &mut buf, offset, &mut read)?;
    entry.source.verify()?;
    Ok(Scanned {
        diagnostic: Diagnostic {
            offset,
            head,
            boundary,
            metrics,
            current: offset == size,
        },
        outcome,
        read,
    })
}

fn guards(
    file: &mut File,
    buf: &mut [u8],
    offset: u64,
    read: &mut u64,
) -> Result<(String, String)> {
    let len = offset.min(GUARD);
    let mut digest = |start: u64| -> Result<String> {
        file.seek(SeekFrom::Start(start))?;
        let bytes = &mut buf[..len as usize];
        file.read_exact(bytes)?;
        *read += len;
        Ok(format!("{:x}", Sha256::digest(bytes)))
    };
    Ok((digest(0)?, digest(offset - len)?))
}
