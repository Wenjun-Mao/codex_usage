use super::*;
use std::io::Write;

fn large_owner(f: &mut Fixture) -> PathBuf {
    let path = f.source(TASK);
    append(&path, &response(0));
    append(&path, &[receipt(TASK, 1)]);
    artifact(f, TASK, 1);
    artifact(f, TASK, 2);
    let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
    file.write_all(br#"{"type":"event_msg","payload":{"type":"user_message","message":"PRIVATE"#)
        .unwrap();
    let padding = vec![b'x'; 128 << 10];
    for _ in 0..400 {
        file.write_all(&padding).unwrap();
    }
    file.write_all(b"\"}}\n").unwrap();
    drop(file);
    append(&path, &[receipt(TASK, 2)]);
    for _ in 0..4 {
        f.language();
    }
    assert_eq!(
        f.scalar::<i64>("SELECT captured_size FROM ledger_generations WHERE status='trusted'"),
        path.metadata().unwrap().len() as i64
    );
    assert_eq!(published(f), json!([2, 2, 2]));
    path
}

#[test]
fn long_frame_is_bounded_and_does_not_publish_an_unverified_prefix() {
    let mut f = Fixture::new();
    let path = large_owner(&mut f);
    archive(&path);
    f.language();
    seed(&f, missing());
    let rev = f.revision();
    f.recover();
    let paused = state(&f);
    let ticket = &paused["checkpoints"][TASK];
    assert!(ticket["archive"].is_string());
    assert!(
        ticket["decoded"]
            .as_u64()
            .is_some_and(|n| n > 0 && n <= 48 << 20)
    );
    assert!(ticket["compressed"].as_u64().is_some_and(|n| n <= 48 << 20));
    assert_eq!(f.images()["pending_tasks"], 1);
    assert_eq!(published(&f), json!([0, 0, 0]));
    assert_eq!(rev, f.revision());
    f.ensure_private();
    f.reopen();
    f.recover();
    assert_eq!(published(&f), json!([2, 2, 2]));
    assert_eq!(rev + 1, f.revision());
    assert_eq!(f.images()["tasks_completed"], 1);
    assert!(!path.exists());
    unchanged(&mut f);

    // Restore just the durable ticket after the decoder is gone. The
    // first loss restarts safely, a second cannot replay indefinitely.
    f.reopen();
    seed(&f, paused);
    f.recover();
    let mut retry = state(&f);
    assert_eq!(retry["checkpoints"][TASK]["restarted"], true);
    retry["checkpoints"][TASK]["decoded"] = json!(0);
    seed(&f, retry);
    f.recover();
    assert_eq!(f.images()["tasks_unavailable"], 1);
    assert_eq!(published(&f), json!([0, 0, 0]));
    unchanged(&mut f);
}

#[test]
fn stale_pending_plain_cursor_restarts_with_current_owner_then_terminates() {
    let mut f = Fixture::new();
    let path = large_owner(&mut f);
    seed(&f, missing());
    f.recover();
    let before = state(&f);
    let cursor = &before["checkpoints"][TASK];
    assert!(cursor["owner_seal"].is_string());
    assert_eq!(cursor["byte_offset"], 48 << 20);
    assert_eq!(published(&f), json!([1, 1, 1]));
    // Normal appends rotate onto a replacement inode and generation. A
    // fresh proof must not consume the old cursor, even if the bytes match.
    let other = path.with_extension("replacement");
    fs::copy(&path, &other).unwrap();
    fs::rename(other, &path).unwrap();
    f.language();
    seed(&f, before.clone());
    f.reopen();
    f.recover();
    let current = state(&f);
    assert_ne!(
        current["checkpoints"][TASK]["source_inode"],
        cursor["source_inode"]
    );
    assert_eq!(published(&f), json!([1, 1, 1]));
    let mut stale = current;
    stale["checkpoints"][TASK]["state_json"] = json!("{}");
    seed(&f, stale);
    f.recover();
    assert_eq!(published(&f), json!([1, 1, 1]));
    f.reopen();
    f.recover();
    assert_eq!(published(&f), json!([2, 2, 2]));
    assert_eq!(f.images()["tasks_completed"], 1);
    unchanged(&mut f);
}

#[test]
fn unavailable_candidates_are_capped_and_drain_without_event_revisions() {
    let mut f = Fixture::new();
    let rev = f.revision();
    for n in 0..385 {
        artifact(&f, &format!("33333333-3333-4333-8333-{n:012}"), 1);
    }
    f.recover();
    assert_eq!(f.images()["tasks_unavailable"], 3 * 128);
    assert_eq!(f.images()["pending_tasks"], 1);
    f.reopen();
    f.recover();
    assert_eq!(f.images()["tasks_unavailable"], 385);
    assert_eq!(f.images()["pending_tasks"], 0);
    assert_eq!(f.revision(), rev);
    unchanged(&mut f);
}

#[test]
fn archive_publication_failure_rolls_back_state_and_all_receipts() {
    let mut f = Fixture::new();
    let path = owner(&mut f);
    archive(&path);
    seed(&f, missing());
    let rev = f.revision();
    f.db.execute_batch(
        "CREATE TEMP TRIGGER refuse_second BEFORE INSERT ON ledger_image_events
         WHEN EXISTS(SELECT 1 FROM ledger_image_events)
         BEGIN SELECT RAISE(ABORT,'synthetic write failure'); END;",
    )
    .unwrap();
    assert!(usage_signals::recover(&mut f.db, &f.home).is_err());
    assert_eq!(f.revision(), rev);
    assert_eq!(state(&f), missing());
    assert_eq!(published(&f), json!([0, 0, 0]));
    assert_eq!(f.scalar::<i64>("SELECT count(*) FROM image_operations"), 0);
    f.reopen();
    f.recover();
    assert_eq!(published(&f), json!([2, 2, 2]));
    assert_eq!(f.revision(), rev + 1);
    unchanged(&mut f);
}

#[cfg(unix)]
#[test]
fn neither_a_symlink_nor_a_linked_directory_can_supply_an_archive() {
    use std::os::unix::fs::symlink;
    let mut f = Fixture::new();
    let path = owner(&mut f);
    let zst = archive(&path);
    seed(&f, missing());
    let outside = f.home.join("parked");
    fs::create_dir(&outside).unwrap();
    let parked = outside.join(zst.file_name().unwrap());
    fs::rename(&zst, &parked).unwrap();
    symlink(&parked, &zst).unwrap();
    symlink(&outside, f.home.join("archived_sessions")).unwrap();
    f.recover();
    assert_eq!(state(&f)["unavailable"][TASK], "missing");
    assert_eq!(published(&f), json!([0, 0, 0]));
    unchanged(&mut f);
}
