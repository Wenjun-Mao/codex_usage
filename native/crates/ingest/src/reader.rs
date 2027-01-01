use crate::inventory::{Input, Source};
use anyhow::{Result, bail, ensure};
use regex::bytes::Regex;
use serde::de::{DeserializeSeed, Deserializer, Error, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde_json::Value;
use std::{
    fmt,
    io::{BufRead, BufReader, Read, Seek, SeekFrom, Take},
    sync::LazyLock,
};

pub const MAX_ROW: u64 = 16 << 20;
const PREFIX: u64 = 4096;
const DECODE_LIMIT: &str = "paginated_history_json_projection_limit";

// Bound the tree we retain (including its recursive consumers and Drop).
// serde_json's IgnoredAny scans unneeded values with an iterative stack,
// bounded by the input bytes, even when nested far beyond Value's limit.
struct Projection<'a> {
    depth: usize,
    remaining: &'a mut usize,
}

impl Projection<'_> {
    fn child(&mut self) -> Projection<'_> {
        Projection {
            depth: self.depth + 1,
            remaining: self.remaining,
        }
    }

    // The envelope, then the union of Metadata, turn, usage, quota and
    // transition inputs. Field order and escaped keys must not affect this.
    fn needed(&self, key: &str) -> bool {
        match self.depth {
            0 => matches!(key, "type" | "ordinal" | "timestamp" | "payload"),
            1 => matches!(
                key,
                "type"
                    | "id"
                    | "timestamp"
                    | "cwd"
                    | "source"
                    | "originator"
                    | "cli_version"
                    | "model_provider"
                    | "forked_from_id"
                    | "session_id"
                    | "parent_thread_id"
                    | "memory_mode"
                    | "git"
                    | "history_mode"
                    | "history_base"
                    | "forked_from_ordinal_exclusive"
                    | "model"
                    | "turn_id"
                    | "effort"
                    | "collaboration_mode"
                    | "collaboration_mode_kind"
                    | "info"
                    | "rate_limits"
                    | "arguments"
            ),
            _ => true,
        }
    }
}

impl<'de> DeserializeSeed<'de> for Projection<'_> {
    type Value = Value;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> {
        if self.depth > 24 || *self.remaining == 0 {
            return Err(D::Error::custom(DECODE_LIMIT));
        }
        *self.remaining -= 1;
        d.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Projection<'_> {
    type Value = Value;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a rollout value")
    }
    fn visit_map<M: MapAccess<'de>>(mut self, mut map: M) -> Result<Value, M::Error> {
        let mut fields = serde_json::Map::new();
        while let Some(key) = map.next_key::<String>()? {
            let value = if self.depth == 1 && key == "base_instructions" {
                // Metadata needs presence, not the instruction body.
                match map.next_value::<Option<IgnoredAny>>()? {
                    Some(_) => Value::Bool(true),
                    None => Value::Null,
                }
            } else if self.needed(&key) {
                map.next_value_seed(self.child())?
            } else {
                map.next_value::<IgnoredAny>()?;
                continue;
            };
            fields.insert(key, value);
        }
        Ok(Value::Object(fields))
    }
    fn visit_seq<S: SeqAccess<'de>>(mut self, mut seq: S) -> Result<Value, S::Error> {
        let mut items = Vec::new();
        while let Some(item) = seq.next_element_seed(self.child())? {
            items.push(item);
        }
        Ok(Value::Array(items))
    }
    fn visit_bool<E>(self, v: bool) -> Result<Value, E> {
        Ok(v.into())
    }
    fn visit_i64<E>(self, v: i64) -> Result<Value, E> {
        Ok(v.into())
    }
    fn visit_u64<E>(self, v: u64) -> Result<Value, E> {
        Ok(v.into())
    }
    fn visit_f64<E>(self, v: f64) -> Result<Value, E> {
        Ok(v.into())
    }
    fn visit_str<E>(self, v: &str) -> Result<Value, E> {
        Ok(v.into())
    }
    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
}

pub(crate) fn decode(buf: &[u8]) -> Result<Option<Value>> {
    ensure!(buf.len() as u64 <= MAX_ROW, crate::schedule::OVERSIZE);
    let mut d = serde_json::Deserializer::from_slice(buf);
    let projection = Projection {
        depth: 0,
        remaining: &mut 32_768,
    };
    match projection.deserialize(&mut d) {
        Ok(row) if row.is_object() && d.end().is_ok() => Ok(Some(row)),
        // Don't infer "malformed" from a projection failure. Validate syntax
        // separately without constructing a tree or converting JSON numbers.
        Err(_) if serde_json::from_slice::<IgnoredAny>(buf).is_ok() => bail!(DECODE_LIMIT),
        _ => Ok(None),
    }
}

// Direct image calls and completion events require the entire row. Tool
// results can be drained only after preserving a full prefix for signals.
fn irrelevant(prefix: &[u8]) -> bool {
    static BODY: LazyLock<Regex> = LazyLock::new(|| {
        let stamps = r#"(?:(?:"timestamp"\s*:\s*"[^"\\]*"|"ordinal"\s*:\s*[0-9]+)\s*,\s*)*"#;
        let payload = format!(r#"\s*,\s*{stamps}"payload"\s*:\s*\{{\s*"type"\s*:\s*"#);
        Regex::new(&format!(
            r#"(?x-u)^\s*\{{\s*{stamps}"type"\s*:\s*"
            (?:compacted"
              |response_item"{payload}"
                (?:message|reasoning|(?P<result>function_call_output|custom_tool_call_output))"
              |event_msg"{payload}"
                (?:user_message|agent_message|agent_reasoning|exec_command_end)"
            )"#
        ))
        .unwrap()
    });
    if prefix.len() as u64 == PREFIX {
        return BODY.is_match(prefix);
    }
    BODY.captures(prefix)
        .is_some_and(|m| m.name("result").is_none())
}
pub enum Row {
    Skip,
    Malformed,
    Json(Value),
    Pending,
    Drain,
    Compacted(u64),
}

pub struct Reader {
    reader: BufReader<Take<Input>>,
    pub keep_skipped: bool,
    pub compaction: Option<usage_signals::Compaction>,
    buf: Vec<u8>,
    pub position: u64,
    end: u64,
    clipped: bool,
}
impl Reader {
    pub fn new(s: &Source, start: u64, limit: u64) -> Result<Self> {
        Self::bounded(s, s.open()?, start, limit)
    }
    pub fn bounded(s: &Source, input: Input, start: u64, limit: u64) -> Result<Self> {
        Self::with_buffer(s, input, start, 256 * 1024, limit)
    }
    pub fn header(s: &Source, limit: u64) -> Result<Self> {
        Self::with_buffer(s, s.open()?, 0, 4096, limit)
    }
    fn with_buffer(
        s: &Source,
        mut f: Input,
        start: u64,
        capacity: usize,
        limit: u64,
    ) -> Result<Self> {
        ensure!(s.stamp.size >= start, "source truncated");
        f.seek(SeekFrom::Start(start))?;
        let end = s.stamp.size.min(start.saturating_add(limit));
        let reader = BufReader::with_capacity(capacity, f.take(end - start));
        Ok(Self {
            reader,
            keep_skipped: false,
            compaction: None,
            buf: Vec::new(),
            position: start,
            end,
            clipped: end < s.stamp.size,
        })
    }
    pub fn check(&self, source: &Source) -> Result<()> {
        source.check(self.reader.get_ref().get_ref())
    }
    pub fn next(&mut self, bytes: &mut u64, drain: bool, recovered: bool) -> Result<Row> {
        let before = self.reader.get_ref().limit();
        let result = self.row(drain, recovered);
        *bytes += before - self.reader.get_ref().limit();
        result
    }
    pub fn end(&self) -> u64 {
        self.end
    }
    /// Ephemeral row, or just its first prefix when draining a large body.
    pub fn bytes(&self) -> &[u8] {
        &self.buf
    }
    pub fn prefix(&self) -> &[u8] {
        &self.buf[..self.buf.len().min(PREFIX as usize)]
    }
    fn drained(&mut self, complete: bool) -> Row {
        if self.compaction.as_ref().is_some_and(|c| c.invalid()) {
            return Row::Malformed;
        }
        if !complete {
            // Only a clipped slice can checkpoint the body. Wait for the
            // producer's newline at EOF, preserving the last safe cursor.
            if self.compaction.is_some() && !self.clipped {
                return Row::Pending;
            }
            return Row::Drain;
        }
        match self.compaction.take() {
            Some(c) => c.finish().map_or(Row::Malformed, Row::Compacted),
            None => Row::Skip,
        }
    }
    fn row(&mut self, drain: bool, recovered: bool) -> Result<Row> {
        self.buf.clear();
        if self.position == self.end {
            return Ok(Row::Pending);
        }
        let n = (&mut self.reader)
            .take(PREFIX)
            .read_until(b'\n', &mut self.buf)? as u64;
        ensure!(n > 0, "source truncated while reading");
        self.position += n;
        if recovered && !drain {
            if let Some(c) = &mut self.compaction {
                c.feed(&self.buf);
            } else {
                self.compaction = usage_signals::Compaction::start(&self.buf);
            }
        }
        let skip = drain || self.compaction.is_some() || (!recovered && irrelevant(&self.buf));
        if !self.buf.ends_with(b"\n") && self.position < self.end {
            if skip {
                loop {
                    let part = self.reader.fill_buf()?;
                    ensure!(!part.is_empty(), "source truncated while draining");
                    let newline = part.iter().position(|&b| b == b'\n');
                    let n = newline.map_or(part.len(), |i| i + 1);
                    if let Some(c) = &mut self.compaction {
                        c.feed(&part[..n]);
                    }
                    if self.keep_skipped {
                        self.buf.extend_from_slice(&part[..n]);
                    }
                    self.reader.consume(n);
                    self.position += n as u64;
                    if newline.is_some() || self.position == self.end {
                        return Ok(self.drained(newline.is_some()));
                    }
                }
            }
            self.position += (&mut self.reader)
                .take(MAX_ROW + 1 - n)
                .read_until(b'\n', &mut self.buf)? as u64;
            ensure!(self.buf.len() as u64 <= MAX_ROW, crate::schedule::OVERSIZE);
        }
        if skip {
            return Ok(self.drained(self.buf.ends_with(b"\n")));
        }
        if !recovered && self.buf.iter().all(u8::is_ascii_whitespace) {
            return Ok(Row::Skip);
        }
        let complete = self.buf.ends_with(b"\n");
        if (recovered || self.clipped) && !complete {
            return Ok(Row::Pending);
        }
        if std::str::from_utf8(&self.buf).is_err() {
            if !complete {
                return Ok(Row::Pending);
            }
            ensure!(recovered, "invalid UTF-8 in rollout");
            return Ok(Row::Malformed);
        }
        match decode(self.bytes())? {
            Some(v) => Ok(Row::Json(v)),
            None if !complete => Ok(Row::Pending),
            None => Ok(Row::Malformed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::Inventory;
    use std::fs;

    #[test]
    fn signals_borrow_exact_rows_or_a_full_result_prefix() -> Result<()> {
        let root = tempfile::tempdir()?;
        let dir = root.path().join("sessions");
        fs::create_dir(&dir)?;
        for (outer, kind, tool) in [
            ("event_msg", "item_completed", false),
            ("response_item", "image_generation_call", false),
            ("response_item", "function_call_output", true),
            ("response_item", "custom_tool_call_output", true),
        ] {
            let input = format!(
                r#"{{"type":"{outer}","ordinal":1,"payload":{{"type":"{kind}","data":"{}"}}}}
"#,
                "x".repeat(8192)
            );
            fs::write(dir.join("row.jsonl"), &input)?;
            let inventory = Inventory::load(root.path(), root.path())?;
            let source = &inventory.files[0];
            for limit in [4095, 4096, input.len() as u64] {
                let mut reader = Reader::new(source, 0, limit)?;
                let mut bytes = 0;
                let row = reader.next(&mut bytes, false, false)?;
                let full = limit == input.len() as u64;
                let drained = tool && limit >= 4096;
                match (full, drained) {
                    (true, true) => assert!(matches!(row, Row::Skip)),
                    (true, false) => assert!(matches!(row, Row::Json(_))),
                    (false, true) => assert!(matches!(row, Row::Drain)),
                    (false, false) => assert!(matches!(row, Row::Pending)),
                }
                let length = if drained { 4096 } else { limit as usize };
                assert_eq!(reader.bytes(), &input.as_bytes()[..length]);
                assert_eq!(bytes, limit);
            }
        }
        Ok(())
    }
}
