#![cfg(any(target_os = "linux", target_os = "macos"))]
#[allow(dead_code)]
mod common;

use anyhow::Result;
use usage_fleet::write_export;

#[test]
fn bad_event_clock_emits_no_plain_or_compressed_prefix() -> Result<()> {
    common::isolated(|dir| {
        // The second language event has no speed fact to expose a mismatch.
        for (host, sql) in [
            (
                "language",
                "update ledger_usage_events set timestamp_us=timestamp_us+1
                 where generation_id=100 and source_record_index=1",
            ),
            (
                "image",
                "update ledger_image_events set timestamp_us=timestamp_us+1 where generation_id=100",
            ),
        ] {
            let source = common::fixture(dir, host)?;
            for gzip in [false, true] {
                let mut bytes = Vec::new();
                write_export(&source, false, gzip, &mut bytes)?;
                assert!(!bytes.is_empty());
            }
            let db = usage_ledger::open_writer(&source)?;
            assert_eq!(db.execute(sql, [])?, 1);
            drop(db);
            for gzip in [false, true] {
                let mut bytes = Vec::new();
                assert!(write_export(&source, false, gzip, &mut bytes).is_err());
                assert!(bytes.is_empty());
            }
        }
        Ok(())
    })
}
