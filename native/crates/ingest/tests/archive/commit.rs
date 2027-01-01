//! Force a file change after the background scan and the writer's
//! initial append check, but before the generation swap commits.
use super::*;
use rusqlite::{Connection, functions::FunctionFlags};

fn during_install(db: &Connection, change: impl Fn() + Send + 'static) -> Result<()> {
    db.create_scalar_function("late_change", 0, FunctionFlags::SQLITE_UTF8, move |_| {
        change();
        Ok(1)
    })?;
    db.execute_batch(
        "create temp trigger observe_install after insert on speed_recovery
         begin select late_change(); end;",
    )?;
    Ok(())
}

#[test]
fn growing_page_preserves_proved_prefix_then_resumes_exactly_once() -> Result<()> {
    let (f, _, page) = setup_gap(false);
    let mut db = f.open();
    let end = i64::try_from(page.metadata()?.len())?;
    let active = page.clone();
    during_install(&db, move || append(&active, &[counter(190, 40, 7)]))?;
    assert_eq!(
        drain_on(&f, &mut ArchiveRecovery::default(), &mut db)?,
        Some(1)
    );
    drop(db);
    let size = i64::try_from(page.metadata()?.len())?;
    assert!(size > end);
    assert_eq!(f.totals(), [20, 30]);
    let status: Value = f.scalar(
        "select json_array(g.captured_size,p.byte_offset,r.target_offset,
         s.size_bytes,f.size_bytes,m.session_bytes,json_extract(a.value,'$.more'))
         from ledger_generations g join ledger_sources s using(source_id)
         join speed_recovery r using(generation_id)
         join files f on f.file_key=s.source_key
         join parser_checkpoints p using(file_key) join session_metadata m using(file_key)
         join schema_meta a on a.key='native-language-v1:'||s.source_key
         where g.status='trusted'",
    );
    assert_eq!(status, json!([end, end, end, size, size, size, 1]));
    usage_signals::recover(&mut f.open(), &f.home)?;
    let next = f.capture();
    assert_eq!(next["files_appended"], 1, "{next}");
    assert_eq!(next["pending_bytes"], 0);
    assert_eq!(f.totals(), [20, 30, 40]);
    usage_signals::recover(&mut f.open(), &f.home)?;
    // Counter-only rows supply no timed output, but the timing cursor
    // must still cover the appended bytes rather than report a gap.
    let timing: Value = f.scalar(
        "select json_array(target_offset,r.status,reason) from speed_recovery r
         join ledger_generations g using(generation_id) where g.status='trusted'",
    );
    assert_eq!(timing, json!([size, "unmeasurable", "no_usable_timing"]));
    assert_eq!(f.capture()["source_bytes_read"], 0);
    assert_eq!(f.totals(), [20, 30, 40]);
    Ok(())
}

#[test]
fn late_growth_does_not_authorize_a_changed_prefix_or_parent() -> Result<()> {
    for fault in ["parent", "rewrite", "replace", "truncate", "replica"] {
        let (f, parent, page) = setup_gap(false);
        let revision = f.revision();
        let mut db = f.open();
        during_install(&db, move || {
            match fault {
                "parent" => append(&parent, &[token(7, 1)]),
                "rewrite" => {
                    let mut old = fs::read(&page).unwrap();
                    old.insert(0, b' ');
                    fs::write(&page, old).unwrap();
                }
                "replace" => {
                    let path = page.with_extension("new");
                    fs::copy(&page, &path).unwrap();
                    fs::rename(path, &page).unwrap();
                }
                "truncate" => fs::write(&page, b"short").unwrap(),
                "replica" => {
                    let mirror = page.parent().unwrap().join("mirror");
                    fs::create_dir(&mirror).unwrap();
                    fs::copy(&page, mirror.join(page.file_name().unwrap())).unwrap();
                }
                _ => unreachable!(),
            }
            append(&page, &[counter(190, 40, 7)]);
        })?;
        assert!(
            drain_on(&f, &mut ArchiveRecovery::default(), &mut db).is_err(),
            "{fault}"
        );
        drop(db);
        assert_eq!(f.revision(), revision, "{fault}");
        assert_eq!(f.totals(), [30], "{fault}");
        assert!(f.state()["history_gap_ordinal"].is_number());
    }
    Ok(())
}

// Larger than one archive parser quantum, but small enough for every run.
// The image is before the split; the same timestamp must not imply a second
// operation. A new (incomplete) line arrives after the worker hands off.
#[test]
fn mixed_archive_restarts_preserve_dual_receipts_and_an_unfinished_tail() -> Result<()> {
    use super::receipts::{backfill_receipt, count, done, returned, wrapper};
    use std::io::Write;
    let f = setup();
    let base = f.rollout(THREAD);
    let page = f.rollout(PAGE);
    append(&base, &[header(None), token(100, 1)]);
    let first = header(Some(boundary(THREAD, 2, &base)));
    archive(&base);
    let mut receipt = done(1);
    receipt["timestamp"] = json!("2026-10-13T01:00:40Z");
    append(
        &page,
        &[
            first,
            turn("turn", "gpt-6.3-astra", 3),
            counter(120, 20, 4),
            counter(150, 30, 5),
            wrapper("batch"),
            returned("batch"),
            receipt.clone(),
        ],
    );
    assert_eq!(f.capture()["file_errors"], 0);
    backfill_receipt(&f, receipt);
    assert_eq!(count(&f), json!([1, 1, 0, 1]));
    let pad = [json!({"type":"fixture_padding","value":"x".repeat(128*1024)})];
    for _ in 0..132 {
        append(&page, &pad);
    }
    append(&page, &[counter(203, 53, 141)]);
    for _ in 0..10 {
        let captured = f.capture();
        assert_eq!(captured["file_errors"], 0, "{captured}");
        if captured["pending_files"] == 0 {
            break;
        }
    }
    assert_eq!(f.totals(), [30, 53]);
    let end = i64::try_from(page.metadata()?.len())?;
    let mut worker = ArchiveRecovery::default();
    assert_eq!(worker.advance(&mut f.open(), &f.home, &f.home)?, None);
    assert!(worker.pending());
    drop(worker);
    assert_eq!(f.totals(), [30, 53]);
    let mut db = f.open();
    let active = page.clone();
    let tail = serde_json::to_vec(&counter(280, 77, 142))?;
    let (partial, rest) = tail.split_at(tail.len() / 2);
    let prefix = partial.to_vec();
    during_install(&db, move || {
        fs::OpenOptions::new()
            .append(true)
            .open(&active)
            .unwrap()
            .write_all(&prefix)
            .unwrap();
    })?;
    assert_eq!(
        drain_on(&f, &mut ArchiveRecovery::default(), &mut db)?,
        Some(1)
    );
    drop(db);
    assert_eq!(f.totals(), [20, 30, 53]);
    assert_eq!(count(&f), json!([1, 1, 0, 1]));
    assert_eq!(
        f.scalar::<i64>("select captured_size from ledger_generations where status='trusted'"),
        end
    );
    let pending = f.capture();
    assert_eq!(
        pending["pending_files"], 1,
        "unfinished record must remain pending"
    );
    assert_eq!(f.totals(), [20, 30, 53]);
    let mut file = fs::OpenOptions::new().append(true).open(&page)?;
    file.write_all(rest)?;
    file.write_all(b"\n")?;
    drop(file);
    for _ in 0..2 {
        let captured = f.capture();
        assert_eq!(captured["pending_files"], 0, "{captured}");
        assert_eq!(f.totals(), [20, 30, 53, 77]);
        assert_eq!(count(&f), json!([1, 1, 0, 1]));
        assert_eq!(drain(&f, &mut ArchiveRecovery::default())?, None);
    }
    Ok(())
}
