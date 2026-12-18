//! Cross-runtime identities are valid for one exact rate book. Unknown
//! revisions still work natively but cannot certify reference reports.
use crate::{PRICING_AS_OF, RATES};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::sync::LazyLock;

#[derive(Deserialize)]
struct Contract {
    as_of: String,
    sha256: String,
    revision: String,
    legacy_report: String,
}

struct Identity {
    revision: String,
    report: Option<String>,
}

const COMPAT: &str = include_str!("../data/compatibility.json");

fn identify(as_of: &str, rates: &str, contract: &str) -> Identity {
    let hash = format!("{:x}", Sha256::digest(rates));
    if let Ok(c) = serde_json::from_str::<Contract>(contract)
        && c.as_of == as_of
        && c.sha256 == hash
        && c.revision.starts_with(&format!("{as_of}:accounting:"))
        && c.legacy_report
            .starts_with(&format!("{}:allowance-index-", c.revision))
    {
        return Identity {
            revision: c.revision,
            report: Some(c.legacy_report),
        };
    }
    Identity {
        revision: format!("{as_of}:native:{hash}"),
        report: None,
    }
}

static CURRENT: LazyLock<Identity> = LazyLock::new(|| identify(PRICING_AS_OF, RATES, COMPAT));

pub fn pricing_revision() -> &'static str {
    &CURRENT.revision
}

pub fn legacy_report_revision() -> Option<&'static str> {
    CURRENT.report.as_deref()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unrelated_books_cannot_certify_reference_rows_or_reuse_an_issued_scope() {
        assert!(legacy_report_revision().is_some());
        for candidate in [
            identify("2000-01-01", RATES, COMPAT),
            identify(PRICING_AS_OF, &format!("{RATES} "), COMPAT),
            identify(PRICING_AS_OF, RATES, "{}"),
            identify(
                PRICING_AS_OF,
                RATES,
                &COMPAT.replace("allowance-index-", "unrelated-"),
            ),
        ] {
            assert!(candidate.report.is_none());
            assert_ne!(candidate.revision, pricing_revision());
        }
    }
}
