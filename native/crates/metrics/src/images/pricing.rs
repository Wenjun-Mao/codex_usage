use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

pub const IMAGE_PRICING_REVISION: &str = "gpt-image-2-and-2.5-v2";
const EFFECTIVE_US: i64 = 1_789_171_200_000_000; // 2026-09-12T00:00:00Z

#[derive(Copy, Clone, PartialEq, Eq)]
enum Model {
    Two,
    TwoFive,
    Sunburst,
    Flare,
    Unknown,
}
use Model::*;

impl Model {
    fn label(self) -> &'static str {
        match self {
            Two => "GPT Image 2",
            TwoFive => "GPT Image 2.5",
            Sunburst => "GPT Image 2.5 Sunburst",
            Flare => "GPT Image 2.5 Flare",
            Unknown => "Unresolved image model",
        }
    }
    fn normalize(raw: &str, version: &str) -> Self {
        static PATTERN: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(
                r"^gpt-image-(2(?:\.5)?)(?:-(sunburst|flare))?(?:-[0-9]{4}-[0-9]{2}-[0-9]{2})?$",
            )
            .unwrap()
        });
        let name = raw.trim().to_ascii_lowercase();
        if name == "gpt-image" {
            return match version.trim() {
                "2" | "2.0" => Two,
                "2.5" => TwoFive,
                _ => Unknown,
            };
        }
        let Some(c) = PATTERN.captures(&name) else {
            return Unknown;
        };
        if &c[1] == "2" {
            return Two;
        }
        match c.get(2).map(|s| s.as_str()) {
            Some("sunburst") => Sunburst,
            Some("flare") => Flare,
            _ => TwoFive,
        }
    }
}

// Preserve the first observation on ties. A lower-ranked observation can
// invalidate pricing, but never silently substitute a model for the winner.
fn resolve(items: &[Value]) -> (Model, bool) {
    let mut selected = Unknown;
    let mut best = (0, 0);
    let (mut two, mut two_five, mut sunburst, mut flare) = (false, false, false, false);
    let mut invalid = false;
    for item in items {
        let source = match item["source"].as_str() {
            Some("response_usage") => 4,
            Some("tool_invocation") => 3,
            Some("signed_c2pa") => 2,
            Some("activity_inference") => 1,
            _ => {
                invalid = true;
                continue;
            }
        };
        let confidence = match item["confidence"].as_str() {
            Some("exact") => 3,
            Some("high") => 2,
            Some("low") => 1,
            _ => {
                invalid = true;
                continue;
            }
        };
        let Some(raw) = item["raw_identity"].as_str() else {
            invalid = true;
            continue;
        };
        let model = Model::normalize(raw, item["version"].as_str().unwrap_or_default());
        if (source, confidence) > best {
            best = (source, confidence);
            selected = model;
        }
        two |= model == Two;
        two_five |= matches!(model, TwoFive | Sunburst | Flare);
        sunburst |= model == Sunburst;
        flare |= model == Flare;
    }
    (
        selected,
        invalid || (two && two_five) || (sunburst && flare),
    )
}

pub(super) struct Valuation {
    pub label: &'static str,
    pub api: Option<f64>,
    pub credits: Option<f64>,
    pub equivalent: bool,
    pub allow_scenario: bool,
}

pub(super) fn value(at: i64, evidence: &[Value], usage: &Value) -> Valuation {
    let (model, conflict) = resolve(evidence);
    let mut result = Valuation {
        label: model.label(),
        api: None,
        credits: None,
        equivalent: false,
        // A generic or missing identity permits a labelled proxy, not a
        // model attribution. Unknown explicit variants are not GPT Image 2.
        allow_scenario: at >= EFFECTIVE_US
            && !conflict
            && evidence.iter().all(|item| {
                let name = item["raw_identity"].as_str().unwrap_or_default().trim();
                let version = item["version"].as_str().unwrap_or_default().trim();
                matches!(version, "" | "2" | "2.0")
                    && (name.eq_ignore_ascii_case("gpt-image")
                        || Model::normalize(name, version) == Two)
            }),
    };
    if at < EFFECTIVE_US || conflict || model == Unknown {
        return result;
    }

    // A reported zero is billable evidence; a missing category isn't. The
    // credit schedule has one additional required category (text output).
    let million = |field: &str| usage[field].as_u64().map(|v| v as f64 / 1_000_000.);
    if let (Some(text), Some(cached), Some(image), Some(reused), Some(output)) = (
        million("text_input_tokens"),
        million("cached_text_input_tokens"),
        million("image_input_tokens"),
        million("cached_image_input_tokens"),
        million("image_output_tokens"),
    ) {
        result.api = Some(text * 5. + cached * 1.25 + image * 8. + reused * 2. + output * 30.);
        if let Some(written) = million("text_output_tokens") {
            result.credits = Some(
                text * 125.
                    + cached * 31.25
                    + written * 250.
                    + image * 200.
                    + reused * 50.
                    + output * 750.,
            );
            result.equivalent = model != Two;
        }
    }
    result
}
