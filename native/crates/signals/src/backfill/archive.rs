//! A zstd frame cannot resume at an arbitrary decoded byte. Keep one
//! bounded, speculative decoder in memory, never a plaintext file or raw
//! checkpoint. No operation leaves this module before the final frame proof.
use super::{Changes, Step};
use crate::{
    recovery, rows,
    session::{Context, Output, Session},
    settle,
    source::{SLICE, Source, Stamp, WINDOW, open_file, stamp},
};
use anyhow::{Result, ensure};
use rusqlite::Connection;
use ruzstd::decoding::{BlockDecodingStrategy, FrameDecoder};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{BufReader, ErrorKind, Read, Seek, SeekFrom},
    path::Path,
    sync::Mutex,
};

// Same page, window and projection ceilings as ingest's archive lane.
// Reserve room for a whole zstd block, header and trailing checksum.
const MAX_PAGE: u64 = 8 << 30;
const MAX_WINDOW: u64 = 8 << 20;
const MAX_PROJECTION: usize = 64 << 20;
const BLOCK: u64 = (128 << 10) + 7;
const INVALID: &str = "unverified image archive";

struct Frame {
    decoder: FrameDecoder,
    opened: Stamp,
    session: Session,
    index: i64,
    decoded: u64,
    head: Sha256,
    boundary: Sha256,
    buffer: Vec<u8>,
    changes: Changes,
    projected: usize,
    headers: usize,
}

impl Frame {
    fn open(file: &mut File, s: &Source, ctx: &Context) -> Result<Self> {
        let opened = stamp(file)?;
        ensure!(
            (1..=MAX_PAGE).contains(&opened.size)
                && (1..=MAX_PAGE).contains(&s.size)
                && s.inode != 0,
            INVALID
        );
        let mut decoder = FrameDecoder::new();
        decoder.set_max_window_size(MAX_WINDOW);
        decoder.init(file)?;
        // Codex writes one frame with a pledged length. Neither a missing
        // length nor a longer, untrusted suffix is an exact archive.
        ensure!(decoder.content_size() == s.size, INVALID);
        Ok(Self {
            decoder,
            opened,
            session: Session::initial(&ctx.stem),
            index: 0,
            decoded: 0,
            head: Sha256::new(),
            boundary: Sha256::new(),
            buffer: Vec::new(),
            changes: Changes::new(),
            projected: 0,
            headers: 0,
        })
    }

    fn parse(
        &mut self,
        db: &Connection,
        s: &Source,
        ctx: &Context,
        task: &str,
        end: bool,
    ) -> Result<()> {
        let start = self.index;
        let mut output = Output::default();
        let used = rows::parse(
            &self.buffer,
            end,
            &mut self.session,
            ctx,
            &mut self.index,
            &mut output,
        )?;
        self.headers += output.headers;
        ensure!(
            used > 0
                && (!end || used == self.buffer.len())
                && self.headers == 1
                && self.session.task() == task
                && self.index <= s.records
                && settle::aligned(db, s.generation, start, &output.speed)?,
            INVALID
        );
        ctx.opening.check(&self.session)?;
        self.buffer.drain(..used);
        for (id, op) in output.images {
            ensure!(op.task_id == task, INVALID);
            self.projected = self
                .projected
                .saturating_add(serde_json::to_vec(&op)?.len() + id.len());
            ensure!(self.projected <= MAX_PROJECTION, INVALID);
            op.put(id, &mut self.changes);
        }
        Ok(())
    }

    fn advance(
        &mut self,
        db: &Connection,
        file: &mut File,
        s: &Source,
        ctx: &Context,
        task: &str,
    ) -> Result<bool> {
        ensure!(stamp(file)? == self.opened, INVALID);
        let base = self.decoder.bytes_read_from_source();
        file.seek(SeekFrom::Start(base))?;
        let mut reader = BufReader::with_capacity(128 << 10, file.take(SLICE));
        let mut remaining = SLICE;
        // Bound both compressed input and output. Even an archive made
        // entirely of empty blocks cannot monopolize an image slot.
        let initial_blocks = self.decoder.blocks_decoded();
        while remaining != 0 {
            let available = self.decoder.can_collect();
            if available == 0 {
                if self.decoder.is_finished()
                    || self.decoder.bytes_read_from_source() - base > SLICE - BLOCK
                    || self.decoder.blocks_decoded() - initial_blocks >= 4096
                {
                    break;
                }
                self.decoder
                    .decode_blocks(&mut reader, BlockDecodingStrategy::UptoBlocks(1))?;
                continue;
            }
            let offset = self.buffer.len();
            let n = available
                .min(remaining as usize)
                .min(SLICE as usize - offset);
            ensure!(n > 0, INVALID);
            self.buffer.resize(offset + n, 0);
            let bytes = &mut self.buffer[offset..];
            self.decoder.read_exact(bytes)?;
            let n = n as u64;
            let prefix = WINDOW.saturating_sub(self.decoded).min(n);
            let suffix = s
                .size
                .saturating_sub(WINDOW)
                .saturating_sub(self.decoded)
                .min(n);
            self.head.update(&bytes[..prefix as usize]);
            self.boundary.update(&bytes[suffix as usize..]);
            remaining -= n;
            self.decoded += n;
            ensure!(self.decoded <= s.size, INVALID);
            if self.buffer.len() == SLICE as usize && self.decoded < s.size {
                self.parse(db, s, ctx, task, false)?;
            }
        }
        let d = &self.decoder;
        if !(d.is_finished() && d.can_collect() == 0) {
            ensure!(
                d.bytes_read_from_source() > base || remaining < SLICE,
                INVALID
            );
            return Ok(false);
        }
        ensure!(
            d.bytes_read_from_source() == self.opened.size
                && d.get_checksum_from_data()
                    .is_none_or(|v| Some(v) == d.get_calculated_checksum())
                && self.decoded == s.size
                && hex::encode(self.head.clone().finalize()) == s.head
                && hex::encode(self.boundary.clone().finalize()) == s.boundary,
            INVALID
        );
        self.parse(db, s, ctx, task, true)?;
        ensure!(
            self.index == s.records && self.session.row_drain.projection.is_none(),
            INVALID
        );
        Ok(true)
    }
}

// The collector serializes captures but may use a different thread and a
// newly opened SQLite connection each time. Never retain an open descriptor.
// The committed ticket, ledger identity and owner must all match to resume.
struct Paused {
    ledger: String,
    ticket: Value,
    frame: Box<Frame>,
}

static PAUSED: Mutex<Option<Paused>> = Mutex::new(None);

pub(super) fn read(
    db: &Connection,
    home: &Path,
    s: &Source,
    path: &Path,
    task: &str,
    fingerprint: &str,
    checkpoint: Option<&Value>,
) -> Result<Step> {
    let ctx = recovery::context(db, home, s)?;
    let ledger = usage_ledger::file_identity(db)?;
    let prior = checkpoint.filter(|v| v["archive"] == fingerprint);
    let saved = PAUSED
        .lock()
        .unwrap()
        .take_if(|p| p.ledger == ledger && prior == Some(&p.ticket));
    let mut restarted = prior.is_some_and(|v| v["restarted"] == true);
    let mut file = open_file(home, path)?;
    let mut frame = if let Some(p) = saved {
        p.frame
    } else {
        // A process restart loses the decoder, not a verified publication.
        // Allow one clean retry, never an endless replay of a long prefix.
        ensure!(!restarted, INVALID);
        restarted = prior.is_some();
        Box::new(Frame::open(&mut file, s, &ctx)?)
    };
    let complete = frame.advance(db, &mut file, s, &ctx, task)?;
    ensure!(
        stamp(&file)? == frame.opened
            && stamp(&open_file(home, path)?)? == frame.opened
            && path
                .with_extension("")
                .symlink_metadata()
                .is_err_and(|e| e.kind() == ErrorKind::NotFound),
        INVALID
    );
    if complete {
        return Ok(Step::Complete(frame.changes));
    }
    let ticket = json!({
        "archive":fingerprint,
        "compressed":frame.decoder.bytes_read_from_source(),
        "decoded":frame.decoded,
        "restarted":restarted,
    });
    *PAUSED.lock().unwrap() = Some(Paused {
        ledger,
        ticket: ticket.clone(),
        frame,
    });
    Ok(Step::Slice(Changes::new(), ticket))
}
