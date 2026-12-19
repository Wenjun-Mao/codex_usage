use super::{index::Index, stream::Frame};
use crate::{
    history::{self, Baseline},
    inventory::{Guards, Input, Source, uuid},
    state::{Boundary, Metadata},
};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{path::Path, time::Instant};

const MAX_CHAIN_BYTES: u64 = 12 << 30;
const SLICE: u64 = 128 << 20;

// Bind the descriptor and byte range before dispatch. A live writer can append
// between any two steps, including while we are still decoding the predecessor.
pub(super) struct Leaf {
    pub source: Source,
    pub input: Input,
    pub guards: Guards,
}

pub(super) struct Chain {
    pub pins: Vec<Source>,
    pub index: Index,
    leaf: Option<Leaf>,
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
        let mut input = source.open()?;
        let size = source.stamp.size;
        let windows = input.windows(size, &mut 0)?;
        let head = windows
            .head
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
        ensure!(windows.tail.last() == Some(&b'\n'), "unfinished leaf");
        source.check(&input)?;
        self.next = Some(meta.history_base.context("no predecessor")?);
        self.leaf = Some(Leaf {
            source,
            input,
            guards: windows.guards(size),
        });
        Ok(())
    }

    pub fn current_leaf(&mut self) -> Result<Leaf> {
        self.leaf.take().context("missing archive leaf")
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

#[test]
fn append_before_worker_start_keeps_the_selected_extent() -> Result<()> {
    use std::{fs, io::Write};

    const TASK: &str = "11111111-1111-4111-8111-111111111111";
    const PAGE: &str = "22222222-2222-4222-8222-222222222222";
    let root = tempfile::tempdir()?;
    let home = root.path().join("home");
    fs::create_dir_all(home.join("sessions"))?;
    let path = home.join(format!(
        "sessions/rollout-2026-12-17T12-00-00-{TASK}_{PAGE}.jsonl"
    ));
    let header = serde_json::json!({
        "type":"session_meta", "ordinal":2, "timestamp":"2026-12-17T17:00:00Z",
        "payload":{"id":TASK, "history_mode":"paginated",
            "history_base":{"thread_id":TASK,"end_ordinal_exclusive":2,"end_byte_offset":50}}
    });
    fs::write(&path, format!("{header}\n"))?;
    let mut chain = Chain::begin(Index::load(&home, &home)?, &path, PAGE)?;
    let before = chain.pins[0].stamp;
    writeln!(fs::OpenOptions::new().append(true).open(&path)?, "{{}}")?;
    let mut leaf = chain.current_leaf()?;
    assert_eq!(chain.pins[0].stamp, before);
    assert_eq!(leaf.source.stamp, before);
    assert_eq!(
        leaf.input.windows(before.size, &mut 0)?.guards(before.size),
        leaf.guards
    );
    assert_eq!(chain.appended()?.stamp.size, before.size + 3);
    Ok(())
}
