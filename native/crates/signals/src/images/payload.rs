use crate::encoding::text;
use regex::Regex;
use serde_json::{Value, json};
use std::sync::LazyLock;

pub const LIMIT: usize = 64 * 1024;
static NESTED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"await\s+tools\.image_gen__imagegen\s*\(").unwrap());

pub fn field<'a>(v: &'a Value, k: &str) -> &'a str {
    text(&v[k]).trim()
}

pub fn first<'a>(v: &'a Value, keys: &[&str]) -> &'a str {
    keys.iter()
        .map(|k| field(v, k))
        .find(|s| !s.is_empty())
        .unwrap_or_default()
}

pub fn integer(v: &Value) -> Option<i64> {
    v.as_i64()
        .or_else(|| text(v).trim().parse().ok())
        .or_else(|| {
            v.as_f64()
                .filter(|x| x.abs() < i64::MAX as f64)
                .map(|x| x as i64)
        })
}

pub fn truth(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Array(a) => !a.is_empty(),
        Value::Object(m) => !m.is_empty(),
        Value::String(s) => !s.is_empty(),
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::Null => false,
    }
}

pub fn dimensions(v: &Value) -> Option<(i64, i64)> {
    if let Some(pair) = integer(&v["width"]).zip(integer(&v["height"])) {
        return Some(pair);
    }
    let (w, h) = first(v, &["size", "dimensions"]).split_once(['x', 'X'])?;
    if ![w, h]
        .iter()
        .all(|s| (2..=5).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    Some((w.parse().ok()?, h.parse().ok()?))
}

pub fn has_inputs(v: &Value) -> bool {
    v["referenced_image_paths"]
        .as_array()
        .is_some_and(|a| !a.is_empty())
        || integer(&v["num_last_images_to_include"]).is_some_and(|n| n > 0)
        || ["input_image", "image", "mask"]
            .iter()
            .any(|&k| truth(&v[k]))
}

pub fn decoded(s: &str) -> Value {
    if s.len() <= LIMIT {
        serde_json::from_str(s).unwrap_or_default()
    } else {
        Value::Null
    }
}

pub fn arguments(p: &Value) -> Option<Value> {
    let name = first(p, &["name", "tool_name"]).to_ascii_lowercase();
    match field(p, "type").to_ascii_lowercase().as_str() {
        "function_call"
            if matches!(name.as_str(), "image_gen" | "imagegen" | "image_generation")
                || name.ends_with("__imagegen") => {}
        "custom_tool_call" if name == "exec" => {
            let src = field(p, "input");
            let offset = NESTED.find(src)?.end();
            if p["arguments"].is_null() {
                let arg = src[offset..].trim_start();
                let raw = &arg.as_bytes()[..arg.len().min(LIMIT)];
                let v = serde_json::Deserializer::from_slice(raw)
                    .into_iter::<Value>()
                    .next()
                    .and_then(Result::ok);
                return Some(match v {
                    Some(Value::String(s)) => decoded(&s),
                    Some(v @ Value::Object(_)) => v,
                    _ if raw.starts_with(b"{") => js_metadata(raw),
                    _ => Value::Null,
                });
            }
        }
        _ => return None,
    }
    Some(if p["arguments"].is_object() {
        p["arguments"].clone()
    } else {
        decoded(text(&p["arguments"]))
    })
}

// The exec wrapper may contain a JS object literal, not JSON. Never evaluate
// it. Only inspect unquoted top-level keys, skipping strings and nested objects.
fn js_metadata(src: &[u8]) -> Value {
    let mut result = json!({});
    let mut i = 0;
    let mut depth = 0;
    while i < src.len() {
        let b = src[i];
        i += 1;
        match b {
            b'"' | b'\'' | b'\x60' => {
                while i < src.len() {
                    let c = src[i];
                    i += 1;
                    if c == b {
                        break;
                    }
                    if c == b'\\' {
                        i += 1
                    }
                }
            }
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            _ if depth == 1 && (b.is_ascii_alphabetic() || b"_$".contains(&b)) => {
                let start = i - 1;
                while i < src.len() && (src[i].is_ascii_alphanumeric() || b"_$".contains(&src[i])) {
                    i += 1
                }
                let key = std::str::from_utf8(&src[start..i]).unwrap();
                let Some(raw) = src[i..].trim_ascii_start().strip_prefix(b":") else {
                    continue;
                };
                let val = raw.trim_ascii_start();
                match key {
                    "referenced_image_paths"
                        if val.starts_with(b"[")
                            && !val[1..].trim_ascii_start().starts_with(b"]") =>
                    {
                        result[key] = json!([true])
                    }
                    "input_image" | "image" | "mask" => {
                        result[key] = json!(
                            !["null", "undefined", "false", "''", "\"\""]
                                .iter()
                                .any(|s| val.starts_with(s.as_bytes()))
                        )
                    }
                    "num_last_images_to_include" | "width" | "height" => {
                        let n = val
                            .iter()
                            .take_while(|b| b.is_ascii_digit() || b"+-".contains(b))
                            .count();
                        result[key] = json!(
                            std::str::from_utf8(&val[..n])
                                .ok()
                                .and_then(|s| s.parse::<i64>().ok())
                        )
                    }
                    "size" | "dimensions" if matches!(val.first(), Some(b'"' | b'\'')) => {
                        if let Some(end) = val[1..].iter().take(12).position(|b| *b == val[0]) {
                            result[key] = json!(std::str::from_utf8(&val[1..1 + end]).unwrap_or(""))
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    result
}

pub fn usage(v: &Value) -> Value {
    let image = &v["image_tokens"];
    let read = |k: &str, fallback: &Value| integer(v.get(k).unwrap_or(fallback));
    json!({
        "text_input_tokens":read("text_input_tokens",&v["input_text_tokens"]),
        "cached_text_input_tokens":read("cached_text_input_tokens",&v["input_tokens_details"]["cached_tokens"]),
        "text_output_tokens":read("text_output_tokens",&v["output_text_tokens"]),
        "image_input_tokens":read("image_input_tokens",&image["input_tokens"]),
        "cached_image_input_tokens":read("cached_image_input_tokens",&image["cached_input_tokens"]),
        "image_output_tokens":read("image_output_tokens",&image["output_tokens"]),
        "total_tokens": integer(&v["total_tokens"])
    })
}
