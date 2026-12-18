use super::payload::LIMIT;
use crate::encoding::text;
use crate::source::open_file;
use regex::{Regex, bytes};
use serde_json::Value;
use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Component, Path};
use std::sync::LazyLock;

const UUID: &str = r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}";
pub static TASK: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!("(?i)^{UUID}$")).unwrap());
static ART: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"(?i)exec-{UUID}\.png")).unwrap());
static SIGNED: LazyLock<bytes::Regex> = LazyLock::new(|| {
    bytes::Regex::new(r"(?s-u)softwareAgent.{0,96}gpt-image.{0,48}version.{0,16}(2\.5|2\.0)")
        .unwrap()
});

pub fn basename(name: &str) -> bool {
    ART.find(name).is_some_and(|m| m.len() == name.len())
}

pub fn names(v: &Value) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let mut remaining = LIMIT;
    fn collect(v: &Value, rem: &mut usize, names: &mut BTreeSet<String>) {
        if *rem == 0 {
            return;
        }
        match v {
            Value::Array(a) => {
                for item in a {
                    collect(item, rem, names)
                }
            }
            Value::Object(o) => {
                for (k, v) in o {
                    scan(k, rem, names);
                    collect(v, rem, names);
                }
            }
            Value::String(s) => scan(s, rem, names),
            _ => {}
        }
    }
    fn scan(s: &str, rem: &mut usize, names: &mut BTreeSet<String>) {
        let n = s.len().min(*rem);
        *rem -= n;
        let bounded = String::from_utf8_lossy(&s.as_bytes()[..n]);
        let allowed = |b: &u8| b.is_ascii_alphanumeric() || b"_.-".contains(b);
        for m in ART.find_iter(&bounded) {
            if !bounded.as_bytes()[..m.start()].last().is_some_and(allowed)
                && !bounded.as_bytes().get(m.end()).is_some_and(allowed)
            {
                names.insert(m.as_str().to_owned());
            }
        }
    }
    collect(v, &mut remaining, &mut names);
    names
}

pub struct Metadata {
    pub width: i64,
    pub height: i64,
    pub version: Option<&'static str>,
}

pub fn inspect(home: &Path, task: &str, name: &str) -> Option<Metadata> {
    if !basename(name)
        || task.contains(['/', '\\', ':'])
        || !matches!(
            Path::new(task).components().next(),
            Some(Component::Normal(_))
        )
    {
        return None;
    }
    let mut buf = Vec::new();
    let file = open_file(home, &home.join("generated_images").join(task).join(name)).ok()?;
    file.take(256 * 1024).read_to_end(&mut buf).ok()?;
    if !buf.starts_with(b"\x89PNG\r\n\x1a\n") || buf.len() < 24 {
        return None;
    }
    let dimension = |n| u32::from_be_bytes(buf[n..n + 4].try_into().unwrap()) as i64;
    let version = if memchr::memmem::find(&buf, b"c2pa.actions.v2").is_some()
        && memchr::memmem::find(&buf, b"c2pa.signature").is_some()
    {
        SIGNED
            .captures(&buf)
            .map(|c| if &c[1] == b"2.5" { "2.5" } else { "2.0" })
    } else {
        None
    };
    Some(Metadata {
        width: dimension(16),
        height: dimension(20),
        version,
    })
}

pub fn model(evidence: &[Value]) -> (String, String, String) {
    static MODEL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(gpt-image-2(?:\.5)?)(?:-(sunburst|flare))?(?:-\d{4}-\d{2}-\d{2})?$").unwrap()
    });
    let rank = |v: &Value| {
        let src = match text(&v["source"]) {
            "response_usage" => 4,
            "tool_invocation" => 3,
            "signed_c2pa" => 2,
            _ => 1,
        };
        let confidence = match text(&v["confidence"]) {
            "exact" => 3,
            "high" => 2,
            _ => 1,
        };
        (src, confidence)
    };
    let Some(best) = evidence.iter().rev().max_by_key(|e| rank(e)) else {
        return ("unknown".into(), "unknown".into(), String::new());
    };
    let raw = text(&best["raw_identity"]).trim();
    let normalized = raw.to_ascii_lowercase();
    let (family, variant) = if normalized == "gpt-image" {
        (
            match text(&best["version"]) {
                "2" | "2.0" => "gpt-image-2",
                "2.5" => "gpt-image-2.5",
                _ => "unknown",
            },
            "unknown",
        )
    } else if let Some(m) = MODEL.captures(&normalized) {
        (
            m.get(1).unwrap().as_str(),
            m.get(2).map_or("unknown", |x| x.as_str()),
        )
    } else {
        ("unknown", "unknown")
    };
    (family.into(), variant.into(), raw.into())
}
