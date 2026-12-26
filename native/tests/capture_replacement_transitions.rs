#[path = "../crates/ingest/tests/common/mod.rs"]
mod common;

use common::*;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{fs, path::Path};
use usage_query::{Selection, transitions, visit};

const SOURCE: &str = "https://example.invalid/team/source";
const TARGET: &str = "https://example.invalid/team/target";
const BEFORE: &str = "2026-05-23T21:05:00Z";
const AT: &str = "2026-05-23T21:06:45Z";
const AFTER: &str = "2026-05-23T21:07:00Z";
const WORKDIR: &str = "jsonl:response_item:function_call_workdir";
const STATE: &str = "state_5.sqlite:threads";

fn checkout(f: &Fixture, name: &str, remote: &str) -> String {
    let path = f.home.join(name);
    let git = path.join(".git");
    fs::create_dir_all(&git).unwrap();
    fs::write(
        git.join("config"),
        format!("[remote \"origin\"]\nurl = {remote}.git\n"),
    )
    .unwrap();
    path.to_str().unwrap().to_owned()
}

fn header_for(id: &str, key: &str) -> Value {
    let mut row = meta(id);
    row["payload"]["git"] = json!({"repository_url":format!("{key}.git")});
    row
}

fn usage(stamp: &str, total: i64) -> Value {
    let mut row = token(total, 1);
    row["timestamp"] = json!(stamp);
    row
}

fn call(path: &str) -> Value {
    json!({"type":"response_item","timestamp":AT,"payload":{"type":"function_call",
        "arguments":json!({"workdir":path,"command":"pwd"}).to_string()}})
}

fn state(f: &Fixture, cwd: &str, updated: i64, mention: &str) {
    let db = Connection::open(f.home.join("state_5.sqlite")).unwrap();
    db.execute_batch(
        "create table threads(id text primary key,created_at integer,updated_at integer,
        cwd text,title text,first_user_message text,preview text)",
    )
    .unwrap();
    db.execute(
        "insert into threads values('one',1779570000000,?1,?2,?3,?3,?3)",
        (updated, cwd, mention),
    )
    .unwrap();
}

fn refresh(f: &Fixture) {
    let stats = usage_ingest::capture(&mut f.open(), &f.home, true).unwrap();
    assert_eq!(stats["file_errors"], 0, "{stats}");
}

fn verify(f: &Fixture, path: &str, origin: &str) {
    let mut db = f.open();
    let tx = db.transaction().unwrap();
    let rules = transitions(&tx).unwrap();
    assert_eq!(rules.len(), 1);
    let rule = &rules[0];
    assert_eq!(rule.tasks, ["one"]);
    assert_eq!(rule.source, SOURCE);
    assert_eq!(rule.source_label, "source");
    assert_eq!(rule.target.key, TARGET);
    assert_eq!(rule.target.label, "target");
    assert_eq!(rule.at_us, 1_779_570_405_000_000);
    let (confidence, evidence): (i64, String) = tx
        .query_row(
            "select confidence,evidence_json from ledger_transitions",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(confidence, 100);
    let expected = format!("verified repo path {path} -> {TARGET} (thread one, source {origin})");
    assert_eq!(
        serde_json::from_str::<Vec<String>>(&evidence).unwrap(),
        [expected]
    );
    let s = Selection::parse(
        &serde_json::from_value(json!({"range":["all"]})).unwrap(),
        &json!({"timezone":"UTC"}),
        "2026-05-24T00:00:00Z".parse().unwrap(),
    )
    .unwrap();
    let mut rows = Vec::new();
    visit(&tx, &s, &usage_account::price_book(&tx).unwrap(), |e| {
        rows.push((e.task.to_owned(), e.project.key.clone(), e.value.total()));
        if e.project.key == TARGET {
            assert!(e.project.aliases.iter().any(|s| s == SOURCE));
        } else {
            assert!(!e.project.aliases.iter().any(|s| s == TARGET));
        }
        Ok(())
    })
    .unwrap();
    assert_eq!(
        rows,
        [
            ("one".into(), SOURCE.into(), 100),
            ("one".into(), TARGET.into(), 200),
            ("one".into(), TARGET.into(), 50),
            ("two".into(), SOURCE.into(), 300)
        ]
    );
}

#[test]
fn earliest_verified_workdir_or_updated_state_moves_only_its_thread() {
    for (from_call, from_state) in [(true, false), (false, true), (true, true)] {
        let f = setup();
        let repo = checkout(&f, "target repo", "https://example.invalid/Team/Target");
        let path = f.file("one.jsonl");
        if from_call && !from_state {
            fs::write(&path, b"{malformed json\n").unwrap();
        }
        append(&path, &[header_for("one", SOURCE), usage(BEFORE, 100)]);
        if from_call {
            append(&path, &[call(&repo)]);
        }
        if from_state {
            // State is collected first. A later duplicate cannot replace the earlier evidence.
            let ms = if from_call {
                1_779_570_480_000
            } else {
                1_779_570_405_000
            };
            state(&f, &repo, ms, "");
        }
        append(&path, &[usage(AT, 300), usage(AFTER, 350)]);
        append(
            &f.file("two.jsonl"),
            &[header_for("two", SOURCE), usage(AFTER, 300)],
        );
        refresh(&f);
        if from_call {
            assert_eq!(
                f.scalar::<String>("select raw_path from transition_candidates"),
                repo
            );
        }
        verify(&f, &repo, if from_call { WORKDIR } else { STATE });
    }
}

#[test]
fn no_move_without_an_earlier_distinct_project_on_the_same_thread() {
    let f = setup();
    let repo = checkout(&f, "target", TARGET);
    append(
        &f.file("same.jsonl"),
        &[header_for("same", TARGET), usage(BEFORE, 100), call(&repo)],
    );
    append(
        &f.file("later.jsonl"),
        &[header_for("later", SOURCE), usage(AFTER, 100), call(&repo)],
    );
    append(
        &f.file("other.jsonl"),
        &[header_for("other", SOURCE), usage(BEFORE, 100)],
    );
    append(
        &f.file("none.jsonl"),
        &[header_for("none", SOURCE), call(&repo)],
    );
    refresh(&f);
    assert_eq!(
        f.scalar::<i64>("select count(*) from transition_candidates"),
        3
    );
    assert!(transitions(&f.open()).unwrap().is_empty());
}

#[test]
fn previous_remote_cannot_reverse_a_verified_checkout_replacement() {
    let f = setup();
    let new = checkout(&f, "new", TARGET);
    let old = checkout(&f, "old", SOURCE);
    let commit = "a".repeat(40);
    fs::write(Path::new(&new).join(".git/HEAD"), &commit).unwrap();
    let mut row = header_for("one", SOURCE);
    row["payload"]["git"]["commit_hash"] = json!(commit);
    row["payload"]["cwd"] = json!(new);
    append(&f.file("one.jsonl"), &[row, usage(BEFORE, 100), call(&old)]);
    refresh(&f);
    assert_eq!(
        f.scalar::<String>("select project_key from usage_records"),
        TARGET
    );
    let raw: String = f.scalar("select project_aliases_json from usage_records");
    assert!(
        serde_json::from_str::<Vec<String>>(&raw)
            .unwrap()
            .iter()
            .any(|s| s == SOURCE)
    );
    assert!(transitions(&f.open()).unwrap().is_empty());
}

#[test]
fn prompts_messages_output_and_fixture_paths_are_not_workdir_evidence() {
    let f = setup();
    let repo = checkout(&f, "target", TARGET);
    let fixture = checkout(&f, "fixture", "https://example.invalid/team/fixture");
    let text = format!("Work in repo {repo}. Add a fixture at {fixture}.");
    state(&f, "", 1_779_570_405_000, &format!("Mention {repo}"));
    append(
        &f.file("one.jsonl"),
        &[
            header_for("one", SOURCE),
            usage(BEFORE, 100),
            json!({"timestamp":AT,"type":"event_msg","payload":{"type":"user_message","message":format!("Work in {repo}")}}),
            json!({"timestamp":AT,"type":"response_item","payload":{"type":"message","role":"user",
            "content":[{"type":"input_text","text":text}]}}),
            json!({"timestamp":AT,"type":"response_item","payload":{"type":"function_call_output",
            "output":format!("Directory listing includes {repo}")}}),
        ],
    );
    refresh(&f);
    assert_eq!(
        f.scalar::<i64>("select count(*) from transition_candidates"),
        0
    );
    assert!(transitions(&f.open()).unwrap().is_empty());
}

#[test]
fn missing_malformed_and_external_parent_workdirs_do_not_verify() {
    let f = setup();
    let outer = checkout(&f, "outer", TARGET);
    let external = Path::new(&outer).join("zz_external_projects");
    fs::create_dir(&external).unwrap();
    let bad = checkout(&f, "bad", "http://[broken");
    let missing = f.home.join("missing");
    append(
        &f.file("one.jsonl"),
        &[
            header_for("one", SOURCE),
            usage(BEFORE, 100),
            call(&bad),
            call(missing.to_str().unwrap()),
            call(external.to_str().unwrap()),
        ],
    );
    refresh(&f);
    assert_eq!(
        f.scalar::<i64>("select count(*) from transition_candidates"),
        3
    );
    assert!(transitions(&f.open()).unwrap().is_empty());
}

#[test]
fn exact_workdir_fields_preserve_spaces_and_boundaries() {
    let f = setup();
    let paths = [
        "/synthetic/project and docs",
        r"C:\synthetic\project and docs",
        "C:/synthetic/project and docs/more",
    ];
    let file = f.file("one.jsonl");
    append(&file, &[meta("one")]);
    for raw in paths {
        append(&file, &[call(raw)]);
    }
    append(&file, &[call("/synthetic/project and /synthetic/other")]);
    assert_eq!(f.capture()["file_errors"], 0);
    let db = f.open();
    let mut q = db
        .prepare("select raw_path from transition_candidates order by candidate_index")
        .unwrap();
    let seen = q
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<String>>>()
        .unwrap();
    assert_eq!(
        seen,
        [
            paths[0],
            paths[1],
            paths[2],
            "/synthetic/project",
            "/synthetic/other"
        ]
    );
}

#[test]
fn invalid_utf8_blocks_later_workdir_evidence() {
    let f = setup();
    let repo = checkout(&f, "target", TARGET);
    let file = f.file("one.jsonl");
    let mut bytes = format!("{}\n{}\n", header_for("one", SOURCE), usage(BEFORE, 100)).into_bytes();
    bytes.extend_from_slice(b"\xff\xfe\xfa\n");
    bytes.extend_from_slice(format!("{}\n", call(&repo)).as_bytes());
    fs::write(file, bytes).unwrap();
    let stats = usage_ingest::capture(&mut f.open(), &f.home, true).unwrap();
    assert_eq!(stats["file_errors"], 1);
    assert_eq!(
        f.scalar::<i64>("select count(*) from transition_candidates"),
        0
    );
    assert!(transitions(&f.open()).unwrap().is_empty());
}

#[test]
fn disabled_refresh_preserves_both_dirty_tasks_until_enabled() {
    let f = setup();
    for id in ["one", "two"] {
        let repo = checkout(&f, id, &format!("{TARGET}-{id}"));
        append(
            &f.file(&format!("{id}.jsonl")),
            &[header_for(id, SOURCE), usage(BEFORE, 100), call(&repo)],
        );
    }
    assert_eq!(f.capture()["file_errors"], 0);
    assert!(transitions(&f.open()).unwrap().is_empty());
    assert_eq!(
        f.scalar::<String>(
            "select group_concat(thread_id,',') from
        (select thread_id from dirty_transition_tasks order by thread_id)"
        ),
        "one,two"
    );
    refresh(&f);
    let rules = transitions(&f.open()).unwrap();
    assert_eq!(rules.len(), 2);
    for id in ["one", "two"] {
        assert!(
            rules
                .iter()
                .any(|r| r.tasks == [id] && r.target.key == format!("{TARGET}-{id}"))
        );
    }
    assert_eq!(
        f.scalar::<i64>("select count(*) from dirty_transition_tasks"),
        0
    );
}

#[test]
fn append_publishes_usage_candidates_metadata_and_dirty_owner_together() {
    let f = setup();
    let path = f.file("one.jsonl");
    let mut header = meta("one");
    header["payload"]["cwd"] = json!("/repo/first");
    header["payload"]["memory_mode"] = json!("persistent");
    header["payload"]["base_instructions"] = json!("configured");
    append(
        &path,
        &[
            header,
            call("/repo/first"),
            turn("a", "gpt-5.6", 1),
            usage(BEFORE, 100),
        ],
    );
    assert_eq!(f.capture()["file_errors"], 0);
    append(&path, &[call("/repo/second"), usage(AFTER, 160)]);
    let stats = f.capture();
    assert_eq!(stats["files_parsed"], 1);
    assert_eq!(stats["files_appended"], 1);
    assert_eq!(f.totals(), [100, 60]);
    assert_eq!(
        f.scalar::<i64>("select count(*) from usage_records where file_key='one'"),
        2
    );
    assert_eq!(
        f.scalar::<i64>("select count(*) from transition_candidates"),
        2
    );
    assert_eq!(f.scalar::<i64>("select count(*) from session_metadata where file_key='one'
        and session_id='one' and cwd='/repo/first' and memory_mode='persistent' and has_base_instructions=1"),1);
    assert_eq!(
        f.scalar::<String>("select group_concat(thread_id) from dirty_transition_tasks"),
        "one"
    );
}
