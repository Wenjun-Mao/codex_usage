use super::{index::Index, stream::Frame};
use crate::{
    history::{self, Baseline},
    inventory::{Source, WINDOW, read_at, uuid},
    state::{Boundary, Metadata},
};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{path::Path, time::Instant};

const MAX_CHAIN_BYTES: u64 = 12 << 30;
const SLICE: u64 = 128 << 20;

pub(super) struct Chain {
    pub pins: Vec<Source>,
    pub index: Index,
    pub leaf: Option<Source>,
    pub frame: Option<Box<Frame>>,
    parts: Vec<Baseline>,
    next: Option<Boundary>,
    decoded: u64,
}

impl Chain {
    pub fn begin(index: Index, path: &Path, physical: &str) -> Result<Self> {
        let source = index.page(physical)?;
        let mut chain = Self {
            pins: vec![source.clone()],
            index,
            leaf: None,
            frame: None,
            parts: Vec::new(),
            next: None,
            decoded: 0,
        };
        if source.path == path {
            chain.set_leaf(source)?;
        } else {
            ensure!(
                source.path == path.with_extension("jsonl.zst"),
                "archive path"
            );
            chain.frame = Some(Box::new(Frame::open(source, None)?));
        }
        Ok(chain)
    }

    fn set_leaf(&mut self, source: Source) -> Result<()> {
        let mut f = source.open()?;
        let prefix = read_at(&mut f, 0, WINDOW.min(source.stamp.size), &mut 0)?;
        let head = prefix
            .split_inclusive(|b| *b == b'\n')
            .next()
            .context("empty archive")?;
        let row: Value = serde_json::from_slice(head)?;
        let meta = Metadata::parse(&row, &source)?;
        ensure!(
            row["type"] == "session_meta"
                && head.ends_with(b"\n")
                && meta.history_mode == "paginated"
                && !meta.identity(source.id.as_ref())?.1,
            "not a paginated continuation"
        );
        ensure!(
            read_at(&mut f, source.stamp.size - 1, 1, &mut 0)? == b"\n",
            "unfinished leaf"
        );
        source.check(&f)?;
        self.next = Some(meta.history_base.context("no predecessor")?);
        self.leaf = Some(source);
        Ok(())
    }

    pub fn current_leaf(&mut self) -> Result<Source> {
        let mut leaf = self.leaf.take().context("missing archive leaf")?;
        if leaf.compressed.is_none() && leaf.stable().is_err() {
            // The parser must still bind the new header to the exact same
            // reference and owner before accepting any of its records.
            leaf = self.appended()?;
            self.pins[0] = leaf.clone();
        }
        Ok(leaf)
    }

    pub fn appended(&self) -> Result<Source> {
        let original = &self.pins[0];
        let candidate = self
            .index
            .page(&original.id.as_ref().context("invalid owner")?.physical)?;
        ensure!(
            original.stamp.inode != 0
                && original.stamp.device != 0
                && original.path == candidate.path
                && candidate.stamp.inode == original.stamp.inode
                && candidate.stamp.device == original.stamp.device
                && candidate.stamp.size > original.stamp.size,
            "archive owner changed"
        );
        Ok(candidate)
    }

    fn accept(&mut self, part: (Baseline, Option<Boundary>)) {
        self.parts.push(part.0);
        self.next = part.1;
    }

    fn ancestor(&mut self, reference: Boundary) -> Result<()> {
        let physical = &reference.thread_id;
        ensure!(
            self.pins.len() < 32
                && uuid(physical)
                && !self.pins.iter().any(|s| s
                    .id
                    .as_ref()
                    .is_some_and(|id| id.physical.eq_ignore_ascii_case(physical))),
            "history cycle or extent"
        );
        let source = self.index.page(physical)?;
        self.pins.push(source.clone());
        if source.path.extension().is_some_and(|ext| ext == "zst") {
            self.frame = Some(Box::new(Frame::open(source, Some(reference))?));
        } else {
            ensure!(
                reference.end_byte_offset <= source.stamp.size,
                "shorter predecessor"
            );
            self.accept(history::read_prefix(&source, &reference, &mut 0, 2 << 20)?);
        }
        Ok(())
    }

    /// No staging writes, no database handle, no unbounded drain in one pass.
    pub fn advance(&mut self, started: Instant) -> Result<Option<Baseline>> {
        let before = self.decoded;
        let mut buf = vec![0; 128 << 10];
        loop {
            if let Some(frame) = self.frame.as_mut() {
                if !frame.step(&mut buf, &mut self.decoded)? {
                    ensure!(self.decoded <= MAX_CHAIN_BYTES, "chain too large");
                    if self.decoded - before >= SLICE || started.elapsed() >= super::QUANTUM {
                        return Ok(None);
                    }
                    continue;
                }
                let frame = *self.frame.take().unwrap();
                if let Some(reference) = frame.boundary {
                    self.accept(history::verify_prefix(
                        &frame.source,
                        &reference,
                        &frame.head,
                        &frame.tail,
                    )?);
                } else {
                    let mut source = frame.source;
                    source.path.set_extension("");
                    let stamp = source.stamp;
                    source.stamp.size = frame.head.len() as u64;
                    source.compressed = Some((stamp, frame.head.into()));
                    self.set_leaf(source)?;
                }
            } else if let Some(reference) = self.next.take() {
                self.ancestor(reference)?;
            } else {
                let mut result = self.parts.pop().context("missing boundary")?;
                while let Some(mut child) = self.parts.pop() {
                    child.inherit(result);
                    result = child;
                }
                let usage = result.counter()?;
                ensure!(usage.consistent(), "invalid opening");
                return Ok(Some(result));
            }
        }
    }
}
