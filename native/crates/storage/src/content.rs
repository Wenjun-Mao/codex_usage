//! Byte classifier: only a 4 KiB prefix and a possible split marker survive
//! between chunks of a row. No payload JSON decoding, even for huge records.
use regex::bytes::Regex;
use std::sync::LazyLock;

static TYPE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?-u)"payload"\s*:|"type"\s*:\s*"([^"\\]+)""#).unwrap());
static MEDIA: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r#"(?-u)"(?:url": ?"data:(?:image/|audio/|video/|application/pdf)|(?:image_url|data)": ?"data:image/|audio_url": ?"data:audio/|video_url": ?"data:video/)"#
).unwrap()
});

const PREFIX: usize = 4096;
const OVERLAP: usize = 32;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Metrics {
    pub records: u64,
    pub bytes: u64,
    pub largest: u64,
    pub media_records: u64,
    pub occurrences: u64,
    pub unknown: u64,
}

#[derive(Default)]
pub(crate) struct Row {
    prefix: Vec<u8>,
    carry: Vec<u8>,
    size: u64,
    occurrences: u64,
    compacted: Option<bool>,
}

fn classify(bytes: &[u8]) -> Option<bool> {
    if bytes.iter().find(|b| !b.is_ascii_whitespace() && **b != 11) != Some(&b'{') {
        return None;
    }
    let kind = TYPE.captures(bytes)?.get(1)?.as_bytes();
    kind.is_ascii().then_some(kind == b"compacted")
}

impl Row {
    pub fn push(&mut self, bytes: &[u8], end: bool, totals: &mut Metrics) {
        self.size += bytes.len() as u64;
        if self.prefix.len() < PREFIX {
            let take = (PREFIX - self.prefix.len()).min(bytes.len());
            self.prefix.extend_from_slice(&bytes[..take]);
            if !end && self.prefix.len() < PREFIX {
                return;
            }
            self.compacted = classify(&self.prefix);
            if self.compacted == Some(true) {
                count(&mut self.carry, &mut self.occurrences, &self.prefix);
                count(&mut self.carry, &mut self.occurrences, &bytes[take..]);
            }
        } else if self.compacted == Some(true) {
            count(&mut self.carry, &mut self.occurrences, bytes);
        }
        if !end {
            return;
        }
        match self.compacted {
            None => totals.unknown += 1,
            Some(false) => {}
            Some(true) => {
                totals.records += 1;
                totals.bytes += self.size;
                totals.largest = totals.largest.max(self.size);
                totals.media_records += u64::from(self.occurrences > 0);
                totals.occurrences += self.occurrences;
            }
        }
        self.prefix.clear();
        self.carry.clear();
        self.size = 0;
        self.occurrences = 0;
    }
}

fn count(carry: &mut Vec<u8>, occurrences: &mut u64, bytes: &[u8]) {
    if bytes.is_empty() {
        return;
    }
    let old = carry.len();
    let n = bytes.len().min(OVERLAP);
    carry.extend_from_slice(&bytes[..n]);
    *occurrences += MEDIA
        .find_iter(carry)
        .filter(|m| m.start() < old && m.end() > old)
        .count() as u64;
    *occurrences += MEDIA.find_iter(bytes).count() as u64;
    if bytes.len() >= OVERLAP {
        carry.clear();
        carry.extend_from_slice(&bytes[bytes.len() - OVERLAP..]);
    } else if carry.len() > OVERLAP {
        carry.drain(..carry.len() - OVERLAP);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn split_media_and_header() {
        let body = r#""url": "data:application/pdf","image_url":"data:image/","audio_url": "data:audio/","url":"data:video/","data":"data:image/","data":"data:audio/""#;
        let text = format!(
            " {{\"type\" : \"compacted\", \"payload\":{{{}{} }} }}\r\n",
            " ".repeat(4050),
            body
        );
        for size in [1, 2, 3, 7, 31, 32, 33, 80, 4095, 4096, 8192] {
            let mut row = Row::default();
            let mut metrics = Metrics::default();
            for chunk in text.as_bytes().chunks(size) {
                row.push(chunk, chunk.ends_with(b"\n"), &mut metrics);
            }
            assert_eq!(metrics.occurrences, 5, "{size}");
            assert_eq!(metrics.bytes, text.len() as u64);
            assert_eq!(metrics.media_records, 1);
        }
        assert_eq!(classify(br#"{"payload":{"type":"compacted"}}"#), None);
        assert_eq!(
            classify(br#"{"type":"event_msg","payload":{"type":"compacted"}}"#),
            Some(false)
        );
    }
}
