//! A resumed page needs the ordinal even for a context compaction. Only
//! recognize the producer's exact envelope. Neither body strings nor object
//! keys may enter a checkpoint. A second discriminator must not be hidden.
use super::{Frame, Projection};
use regex::bytes::Regex;
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

#[derive(Serialize, Deserialize)]
pub struct Compaction {
    ordinal: u64,
    syntax: Projection,
}

impl Compaction {
    pub fn start(bytes: &[u8]) -> Option<Self> {
        static PREFIX: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r#"^\{"timestamp":"[^"\\\x00-\x1f]+","ordinal":(0|[1-9][0-9]{0,19}),"type":"compacted","payload":\{"#).unwrap()
        });
        let header = PREFIX.captures(bytes)?;
        let ordinal = std::str::from_utf8(&header[1]).ok()?.parse().ok()?;
        let mut syntax = Projection::default();
        syntax.stack.push(Frame {
            kind: "envelope".into(),
            path: None,
            expect: "value".into(),
            key: None,
            seen: vec![],
        });
        // Feed the opening brace of the body, too.
        syntax.feed(&bytes[header[0].len() - 1..]);
        Some(Self { ordinal, syntax })
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.syntax.feed(bytes);
    }

    pub fn invalid(&self) -> bool {
        self.syntax.error
    }

    pub fn finish(self) -> Option<u64> {
        self.syntax.complete().then_some(self.ordinal)
    }
}
