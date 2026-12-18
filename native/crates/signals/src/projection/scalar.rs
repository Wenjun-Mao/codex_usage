//! JSON scalar grammar; the actual ignored numbers never enter a checkpoint.
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug)]
#[serde(untagged)]
pub(super) enum Scalar {
    Literal { literal: String, position: usize },
    Number { number: String },
}

impl Scalar {
    pub(super) fn new(c: u8) -> Option<Self> {
        let name = match c {
            b't' => "true",
            b'f' => "false",
            b'n' => "null",
            b'-' => "sign",
            b'0' => "zero",
            b'1'..=b'9' => "integer",
            _ => return None,
        };
        Some(if c.is_ascii_alphabetic() {
            Self::Literal {
                literal: name.into(),
                position: 1,
            }
        } else {
            Self::Number {
                number: name.into(),
            }
        })
    }
    pub(super) fn advance(&mut self, c: u8) -> Option<()> {
        match self {
            Self::Literal { literal, position } => {
                if literal.as_bytes().get(*position) != Some(&c) {
                    return None;
                }
                *position += 1;
            }
            Self::Number { number } => {
                let next = match (number.as_str(), c) {
                    ("sign", b'0') => "zero",
                    ("sign" | "integer", b'0'..=b'9') => "integer",
                    ("integer" | "zero", b'.') => "dot",
                    ("dot" | "fraction", b'0'..=b'9') => "fraction",
                    ("integer" | "zero" | "fraction", b'e' | b'E') => "exponent",
                    ("exponent", b'+' | b'-') => "exponent_sign",
                    ("exponent" | "exponent_sign" | "exponent_digits", b'0'..=b'9') => {
                        "exponent_digits"
                    }
                    _ => return None,
                };
                if next != number {
                    *number = next.into()
                }
            }
        }
        Some(())
    }
    pub(super) fn complete(&self) -> bool {
        match self {
            Self::Literal { literal, position } => *position == literal.len(),
            Self::Number { number } => matches!(
                number.as_str(),
                "integer" | "zero" | "fraction" | "exponent_digits"
            ),
        }
    }
}
