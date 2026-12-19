//! Report-only GPT Image 2 scenario. Never write inferred token counts to
//! the usage ledger. Calibration and assumptions: ADR 0043.
use anyhow::{Context, Result};
use serde::Serialize;
use serde_json::Value;

const INPUT_PER_REFERENCE: u64 = 1_424;
const BLENDED_INPUT: u64 = 3_050;
const BLENDED_OUTPUT: u64 = 1_224;
const PROMPT: u64 = 319;

// Sorted short/long side of calculator canvas, low / medium / high output.
// The saved PNG dimensions may be a few pixels off the 16px calculator grid.
const CANVASES: &[(u32, u32, [u64; 3])] = &[
    (944, 1664, [129, 1157, 4628]),
    (1024, 1536, [158, 1372, 5488]),
    (1120, 1408, [187, 1632, 6525]),
    (1088, 1440, [172, 1541, 6249]),
    (1248, 1248, [228, 2050, 8197]),
    (1184, 1328, [201, 1844, 7374]),
    (720, 2160, [72, 683, 2731]),
    (880, 1776, [115, 1027, 4105]),
    (1056, 1488, [158, 1458, 5829]),
];

fn canvas(size: Option<(u32, u32)>) -> Option<[u64; 3]> {
    let (w, h) = size?;
    let (a, b) = (w.min(h), w.max(h));
    CANVASES.iter().find_map(|&(short, long, values)| {
        // At the 3:1 limit, rounding sides independently can exceed the
        // calculator's aspect ratio. Round the short side and keep 3:1.
        let panorama = long == 3 * short && a.checked_mul(3) == Some(b);
        (short.abs_diff(a) <= 8 && (long.abs_diff(b) <= 8 || panorama)).then_some(values)
    })
}

#[derive(Default, Serialize)]
pub(super) struct Estimate {
    pub outputs: u64,
    pub blended_outputs: u64,
    pub reference_count: u64,
    pub image_input_tokens: u64,
    pub image_output_tokens: u64,
    pub text_input_tokens: u64,
    pub api_usd: f64,
    pub credits: f64,
}

impl Estimate {
    pub fn new(
        outputs: u64,
        size: Option<(u32, u32)>,
        quality: &str,
        usage: &Value,
    ) -> Option<Self> {
        if outputs == 0 {
            return None;
        }
        // Never replace a partial receipt (including a reported zero), or
        // stack a full scenario on top of a response-level usage record.
        if let Some(map) = usage.as_object() {
            if map.iter().any(|(k, v)| {
                !v.is_null() && !matches!(k.as_str(), "reference_count" | "image_item_hash")
            }) {
                return None;
            }
        } else if !usage.is_null() {
            return None;
        }
        let refs = match &usage["reference_count"] {
            Value::Null => None,
            v => Some(v.as_u64()?),
        };
        let q = match quality.trim().to_ascii_lowercase().as_str() {
            "" | "auto" | "medium" => 1,
            "low" => 0,
            "high" => 2,
            _ => return None,
        };
        let tokens = match canvas(size) {
            Some(v) => v[q],
            None if q == 1 => BLENDED_OUTPUT,
            None => return None,
        };
        // Legacy rows have no reference inventory. Replace the input prior
        // when a count is available, including a recorded zero.
        let input = match refs {
            Some(n) => n.checked_mul(INPUT_PER_REFERENCE)?,
            None => outputs.checked_mul(BLENDED_INPUT)?,
        };
        let mut e = Self {
            outputs,
            blended_outputs: if refs.is_none() { outputs } else { 0 },
            reference_count: refs.unwrap_or(0),
            image_input_tokens: input,
            image_output_tokens: outputs.checked_mul(tokens)?,
            text_input_tokens: outputs.checked_mul(PROMPT)?,
            ..Self::default()
        };
        e.price();
        Some(e)
    }

    fn price(&mut self) {
        let text = self.text_input_tokens as f64;
        let input = self.image_input_tokens as f64;
        let output = self.image_output_tokens as f64;
        self.api_usd = (5. * text + 8. * input + 30. * output) / 1_000_000.;
        self.credits = (125. * text + 200. * input + 750. * output) / 1_000_000.;
    }

    pub fn add(&mut self, e: &Self) -> Result<()> {
        for (target, n) in [
            (&mut self.outputs, e.outputs),
            (&mut self.blended_outputs, e.blended_outputs),
            (&mut self.reference_count, e.reference_count),
            (&mut self.image_input_tokens, e.image_input_tokens),
            (&mut self.image_output_tokens, e.image_output_tokens),
            (&mut self.text_input_tokens, e.text_input_tokens),
        ] {
            *target = target.checked_add(n).context("image estimate overflow")?;
        }
        self.price();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::canvas;

    #[test]
    fn aspect_limit_respects_both_orientations() {
        for wh in [(2172, 724), (724, 2172)] {
            assert_eq!(canvas(Some(wh)), Some([72, 683, 2731]));
        }
        assert_eq!(canvas(Some((2172, 720))), None);
        assert_eq!(canvas(Some((2700, 900))), None);
    }
}
