use super::{Changes, Operation, artifacts};
use crate::session::Session;
use regex::Regex;
use serde_json::{Value, json};
use std::{path::Path, sync::LazyLock};

static CALL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#""(?:call_id|tool_call_id|id)"\s*:\s*"([^"\\]{1,256})""#).unwrap()
});
static MODEL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#""model"\s*:\s*"([^"\\]{1,256})""#).unwrap());

fn failure(s: &str) -> bool {
    for key in ["error", "status"] {
        for q in ["\"", "\\\""] {
            let marker = format!("{q}{key}{q}");
            let Some((_, v)) = s.split_once(&marker) else {
                continue;
            };
            let Some(value) = v.trim_start().strip_prefix(':').map(str::trim_start) else {
                continue;
            };
            if key == "error" {
                if !["null", "false", "\"\"", "\\\"\\\""]
                    .iter()
                    .any(|x| value.starts_with(x))
                {
                    return true;
                }
            } else if ["error", "failed", "failure"]
                .iter()
                .any(|word| value.trim_start_matches(['\\', '"']).starts_with(word))
            {
                return true;
            }
        }
    }
    false
}

impl Session {
    // Only a known call/output header may activate prefix extraction. In
    // particular, never treat a snippet inside a message as a tool result.
    pub fn bounded_image(&mut self, home: &Path, kind: &str, raw: &[u8], out: &mut Changes) {
        if !matches!(
            kind,
            "function_call" | "function_call_output" | "custom_tool_call_output"
        ) {
            return;
        }
        let prefix = String::from_utf8_lossy(raw);
        let Some(id) = CALL.captures(&prefix) else {
            return;
        };
        let call = &id[1];
        let model = MODEL
            .captures(&prefix)
            .map(|m| m[1].to_owned())
            .unwrap_or_default();
        let s = prefix.to_ascii_lowercase();
        if kind == "function_call" && (s.contains("imagegen") || s.contains("image_gen")) {
            let k = if s.contains("referenced_image") {
                "edit_reference"
            } else {
                "generate"
            };
            let mut op = Operation::new(self, call, "", k, &Value::Null);
            op.evidence(&model, "tool_invocation", "high", "");
            self.save_image(op, true, out);
        } else if let Some(mut op) = self
            .image_capture
            .iter()
            .find(|op| op.tool_call_id == call)
            .cloned()
        {
            op.evidence(&model, "response_usage", "high", "");
            if failure(&s) {
                op.outcome = "failed".into()
            } else {
                let names = artifacts::names(&json!(prefix));
                if !names.is_empty() {
                    op.inspect(home, &names);
                    op.output_count = names.len() as i64;
                    op.outcome = "succeeded".into();
                    op.bind_single_output(&names);
                } else if ["\"data\"", "\"images\"", "\\\"data\\\"", "\\\"images\\\""]
                    .iter()
                    .any(|marker| s.contains(marker))
                {
                    op.outcome = "succeeded".into()
                }
            }
            let pending = op.outcome == "attempted";
            self.save_image(op, pending, out)
        }
    }
}
