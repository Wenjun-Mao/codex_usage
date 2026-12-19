//! Decode one archived page in slices. Retain only an ancestor's header
//! and boundary, not its content. A leaf must fit the parser's file limit.
use crate::{
    history::TAIL,
    inventory::{Source, WINDOW},
    reader::MAX_ROW,
    state::Boundary,
};
use anyhow::{Result, ensure};
use ruzstd::decoding::{FrameDecoder, StreamingDecoder};
use std::{
    fs::File,
    io::{BufRead, BufReader, Read},
};

const MAX_WINDOW: u64 = 8 << 20;
const MAX_PAGE: u64 = 8 << 30;
const STEP: usize = 128 << 10;

pub(super) struct Frame {
    decoder: StreamingDecoder<BufReader<File>, FrameDecoder>,
    pub source: Source,
    pub boundary: Option<Boundary>,
    pub head: Vec<u8>,
    pub tail: Vec<u8>,
    count: u64,
}

impl Frame {
    pub fn open(source: Source, boundary: Option<Boundary>) -> Result<Self> {
        let max = if boundary.is_some() {
            MAX_PAGE
        } else {
            MAX_ROW
        };
        ensure!(
            source.stamp.size <= max && source.stamp.size > 0,
            "archive size"
        );
        let file = BufReader::with_capacity(STEP, source.file()?);
        let decoder = StreamingDecoder::new_with_max_window_size(file, MAX_WINDOW)?;
        // Codex writes a single frame with an explicit content length. Never
        // allocate from that declaration or accept a truncated/ambiguous frame.
        let size = decoder.decoder.content_size();
        ensure!(size != 0 && size <= max, "unbounded archive");
        if let Some(b) = &boundary {
            ensure!(b.end_byte_offset <= size, "archive extent");
        }
        Ok(Self {
            decoder,
            source,
            boundary,
            head: Vec::new(),
            tail: Vec::new(),
            count: 0,
        })
    }

    pub fn step(&mut self, scratch: &mut [u8], decoded: &mut u64) -> Result<bool> {
        let size = self.decoder.decoder.content_size();
        let n = self.decoder.read(scratch)?;
        if n == 0 {
            let d = &self.decoder.decoder;
            ensure!(
                self.count == size
                    && d.is_finished()
                    && d.get_checksum_from_data()
                        .is_none_or(|c| Some(c) == d.get_calculated_checksum())
                    && self.decoder.get_mut().fill_buf()?.is_empty(),
                "incomplete archive"
            );
            self.source.stable()?;
            return Ok(true);
        }
        *decoded += n as u64;
        let start = self.count;
        self.count += n as u64;
        ensure!(self.count <= size, "archive overflow");
        let part = &scratch[..n];
        if let Some(r) = &self.boundary {
            let end = r.end_byte_offset;
            let lo = start.max(end.saturating_sub(TAIL));
            let hi = self.count.min(end);
            if lo < hi {
                self.tail
                    .extend_from_slice(&part[(lo - start) as usize..(hi - start) as usize]);
            }
            let needed = (WINDOW as usize).saturating_sub(self.head.len());
            self.head.extend_from_slice(&part[..n.min(needed)]);
        } else {
            self.head.extend_from_slice(part);
        }
        Ok(false)
    }
}
