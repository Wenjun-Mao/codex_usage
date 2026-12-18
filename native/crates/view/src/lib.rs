//! Shared script-free presentation primitives. Only fixed, trusted command
//! names enter command URLs; ledger data is escaped at the HTML boundary.
mod models;
mod numbers;
pub use models::{color, model_order, slot};
pub use numbers::{adaptive_usd, compact, credits, decimal, money, number};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::Value;
use sha2::{Digest, Sha256};

pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            '\0' => out.push('\u{fffd}'),
            _ => out.push(c),
        }
    }
    out
}

pub fn digest(v: &Value) -> String {
    let mut canonical = v.clone();
    canonical.sort_all_objects();
    format!("{:x}", Sha256::digest(canonical.to_string()))
}

const COMMAND: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');
pub fn uri(command: &str, action: &Value) -> String {
    assert!(matches!(
        command,
        "navigateBreakdown" | "navigateAllowanceHistory" | "navigateSpeed"
    ));
    let args = format!("[{action}]");
    format!(
        "command:codexUsage.{command}?{}",
        utf8_percent_encode(&args, COMMAND)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn untrusted_text_and_command_encoding() {
        assert_eq!(escape("\"'<b>&"), "&quot;&#x27;&lt;b&gt;&amp;");
        let link = uri("navigateBreakdown", &json!({"x":"a\"</a>? &"}));
        assert!(!link.contains(['<', '>', '&', '"', ' ']));
        assert_eq!(
            digest(&json!({"b":{"a":1,"b":2},"a":2})),
            digest(&json!({"a":2,"b":{"b":2,"a":1}}))
        );
    }
}
