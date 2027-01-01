//! Streaming response headers. Ignored string bodies are validated in place,
//! including across UTF-8 and JSON escape splits, never added to a checkpoint.
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::LazyLock;

type Path = Option<Vec<String>>;
static SPECIAL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"["\\\x00-\x1f]"#).unwrap());

#[derive(Serialize, Deserialize, Debug)]
struct Frame {
    kind: String,
    path: Path,
    expect: String,
    key: Option<String>,
    seen: Vec<String>,
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum Token {
    String {
        key: bool,
        path: Path,
        raw: Option<String>,
        escape: bool,
        unicode: u8,
    },
    Scalar {
        path: Path,
        scalar: Scalar,
    },
}
mod compacted;
pub use compacted::Compaction;
mod scalar;
#[cfg(test)]
mod tests;
use scalar::Scalar;

#[derive(Default, Debug, Deserialize, Serialize)]
pub struct Projection {
    #[serde(skip)]
    image_header: bool,
    stack: Vec<Frame>,
    pub value: Value,
    token: Option<Token>,
    done: bool,
    error: bool,
    utf8: String,
}

fn wanted(path: &[String], key: &str, image_header: bool) -> bool {
    match path.len() {
        0 => matches!(key, "timestamp" | "type" | "payload"),
        1 if image_header
            && path[0] == "payload"
            && matches!(key, "id" | "tool_call_id" | "call_id") =>
        {
            true
        }
        1 => matches!(
            key,
            "type" | "role" | "turn_id" | "internal_chat_message_metadata_passthrough"
        ),
        2 => key == "turn_id",
        _ => false,
    }
}

impl Projection {
    // This projection is transient; speed drain checkpoints keep their
    // existing allowlist and never acquire image fields.
    pub fn image_header(bytes: &[u8]) -> Self {
        let mut header = Self {
            image_header: true,
            ..Default::default()
        };
        header.feed(bytes);
        header
    }

    pub fn complete(&self) -> bool {
        self.done
            && !self.error
            && self.utf8.is_empty()
            && self.stack.is_empty()
            && self.token.is_none()
    }

    pub fn interrupted(&self) -> bool {
        !self.error && !self.done && !self.stack.is_empty()
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        if self.error {
            return;
        }
        if self.decode(bytes).is_none() {
            *self = Self {
                error: true,
                ..Self::default()
            }
        }
    }

    fn decode(&mut self, mut bytes: &[u8]) -> Option<()> {
        if !self.utf8.is_empty() {
            let mut prefix = hex::decode(std::mem::take(&mut self.utf8)).ok()?;
            loop {
                match std::str::from_utf8(&prefix) {
                    Ok(s) => {
                        self.feed_text(s)?;
                        break;
                    }
                    Err(e) if e.error_len().is_none() && prefix.len() < 4 => {
                        let Some((b, tail)) = bytes.split_first() else {
                            self.utf8 = hex::encode(prefix);
                            return Some(());
                        };
                        prefix.push(*b);
                        bytes = tail
                    }
                    _ => return None,
                }
            }
        }
        match std::str::from_utf8(bytes) {
            Ok(s) => self.feed_text(s),
            Err(e) if e.error_len().is_none() => {
                let (prefix, tail) = bytes.split_at(e.valid_up_to());
                self.utf8 = hex::encode(tail);
                self.feed_text(std::str::from_utf8(prefix).ok()?)
            }
            _ => None,
        }
    }

    fn value_done(&mut self) {
        if let Some(frame) = self.stack.last_mut() {
            frame.expect = "comma".into()
        } else {
            self.done = true
        }
    }
    fn path(&self) -> Path {
        let Some(f) = self.stack.last() else {
            return Some(vec![]);
        };
        let key = f.key.as_ref()?;
        let mut path = f.path.clone()?;
        if !wanted(&path, key, self.image_header) {
            return None;
        }
        path.push(key.clone());
        Some(path)
    }
    fn store(&mut self, path: &Path, v: Value) -> Option<()> {
        if let Some(path) = path {
            let mut target = &mut self.value;
            for key in path {
                if !target.is_object() {
                    return None;
                }
                target = &mut target[key];
            }
            *target = v;
        }
        Some(())
    }

    fn finish(&mut self) -> Option<()> {
        match self.token.take()? {
            Token::String { key: true, raw, .. } => {
                let frame = self.stack.last_mut()?;
                frame.key = None;
                if let (Some(raw), Some(path)) = (raw, &frame.path) {
                    let val: String = serde_json::from_str(&raw).ok()?;
                    if wanted(path, &val, self.image_header) {
                        if frame.seen.contains(&val) {
                            return None;
                        }
                        frame.seen.push(val.clone());
                        frame.key = Some(val)
                    }
                }
                frame.expect = "colon".into();
                return Some(());
            }
            Token::String {
                key: false,
                path,
                raw,
                ..
            } => {
                if path.is_some() {
                    let val: String = serde_json::from_str(&raw?).ok()?;
                    if val.chars().count() > 256 {
                        return None;
                    }
                    self.store(&path, Value::String(val))?;
                }
            }
            Token::Scalar { path, scalar } => {
                if !scalar.complete() {
                    return None;
                }
                if let Some(p) = &path {
                    if !matches!(scalar,Scalar::Literal{literal,..} if literal=="null")
                        || !matches!(
                            p.last()?.as_str(),
                            "turn_id" | "internal_chat_message_metadata_passthrough"
                        )
                    {
                        return None;
                    }
                    self.store(&path, Value::Null)?;
                }
            }
        }
        self.value_done();
        Some(())
    }

    fn feed_text(&mut self, mut s: &str) -> Option<()> {
        while !s.is_empty() {
            let c = s.as_bytes()[0];
            if let Some(tok) = &mut self.token {
                match tok {
                    Token::Scalar { scalar, .. } => {
                        if b" \t\r\n,]}".contains(&c) {
                            self.finish()?;
                            continue;
                        }
                        scalar.advance(c)?;
                        s = &s[1..];
                    }
                    Token::String {
                        key,
                        raw,
                        escape,
                        unicode,
                        ..
                    } => {
                        let mut size = 1;
                        let mut closing = false;
                        if *unicode != 0 {
                            if !c.is_ascii_hexdigit() {
                                return None;
                            }
                            *unicode -= 1;
                        } else if *escape {
                            if !b"\"\\/bfnrtu".contains(&c) {
                                return None;
                            }
                            *escape = false;
                            if c == b'u' {
                                *unicode = 4
                            }
                        } else if let Some(m) = SPECIAL.find(s) {
                            size = m.end();
                            match s.as_bytes()[m.start()] {
                                b'"' => closing = true,
                                b'\\' => *escape = true,
                                _ => return None,
                            }
                        } else {
                            size = s.len()
                        }
                        if let Some(buf) = raw {
                            if buf.len() + size <= 2048 {
                                buf.push_str(&s[..size])
                            } else if *key {
                                *raw = None
                            } else {
                                return None;
                            }
                        }
                        s = &s[size..];
                        if closing {
                            self.finish()?
                        }
                    }
                }
                continue;
            }
            if !c.is_ascii() {
                return None;
            }
            s = &s[1..];
            if b" \r\n\t".contains(&c) {
                continue;
            }
            if self.done {
                return None;
            }
            let frame = self.stack.last_mut();
            let expect = frame.as_ref().map_or("value", |f| f.expect.as_str());
            match (expect, c) {
                ("colon", b':') => frame?.expect = "value".into(),
                ("comma" | "key_or_end" | "value_or_end", b'}' | b']') => {
                    let kind = self.stack.pop()?.kind;
                    if !matches!(
                        (c, kind.as_str()),
                        (b'}', "object" | "envelope") | (b']', "array")
                    ) {
                        return None;
                    }
                    self.value_done()
                }
                ("comma", b',') => {
                    let f = frame?;
                    // A validated compaction prefix must end with its body.
                    if f.kind == "envelope" {
                        return None;
                    }
                    f.expect = if f.kind == "object" { "key" } else { "value" }.into()
                }
                ("key" | "key_or_end", b'"') => {
                    self.token = Some(Token::String {
                        key: true,
                        path: None,
                        raw: frame?.path.as_ref().map(|_| "\"".into()),
                        escape: false,
                        unicode: 0,
                    })
                }
                ("value" | "value_or_end", _) => {
                    let path = self.path();
                    let container = path.as_ref().is_some_and(|p| {
                        p.last().is_none_or(|k| {
                            matches!(
                                k.as_str(),
                                "payload" | "internal_chat_message_metadata_passthrough"
                            )
                        })
                    });
                    match c {
                        b'{' | b'[' => {
                            if self.stack.len() >= 64
                                || (path.is_some() && (!container || c != b'{'))
                            {
                                return None;
                            }
                            self.store(&path, json!({}))?;
                            let (kind, expect) = if c == b'{' {
                                ("object", "key_or_end")
                            } else {
                                ("array", "value_or_end")
                            };
                            self.stack.push(Frame {
                                kind: kind.into(),
                                path,
                                expect: expect.into(),
                                key: None,
                                seen: vec![],
                            });
                        }
                        b'"' if !container => {
                            self.token = Some(Token::String {
                                key: false,
                                raw: path.as_ref().map(|_| "\"".into()),
                                path,
                                escape: false,
                                unicode: 0,
                            })
                        }
                        _ => {
                            self.token = Some(Token::Scalar {
                                path,
                                scalar: Scalar::new(c)?,
                            })
                        }
                    }
                }
                _ => return None,
            }
        }
        Some(())
    }
}
