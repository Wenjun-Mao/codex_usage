#[path = "../crates/ingest/tests/common/mod.rs"]
mod common;

use common::{Fixture, append, meta, setup, token, turn};
use serde_json::{Value, json};
use std::{fs, path::Path};
use usage_query::{Selection, Usage, summarize};

const OLD: &str = "https://example.invalid/example/original-widget";
const NEW: &str = "https://example.invalid/fork/widget";
const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn origin(path: &Path, remote: &str) {
    let dir = path.join(".git");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("config"),
        format!("[remote \"origin\"]\n\turl = {remote}\n"),
    )
    .unwrap();
}

fn normalized(path: &Path) -> String {
    path.to_str().unwrap().replace('\\', "/").to_lowercase()
}

fn task(id: &str, cwd: &Path, repo: &str) -> Value {
    let mut row = meta(id);
    row["payload"]["cwd"] = json!(cwd);
    if !repo.is_empty() {
        row["payload"]["git"] = json!({"branch":"main","repository_url":format!("{repo}.git")});
    }
    if id == "child" {
        row["payload"]["source"] =
            json!({"subagent":{"thread_spawn":{"parent_thread_id":"parent"}}});
    }
    row
}

fn write(f: &Fixture, header: Value, n: i64) {
    let file = f.file(&format!(
        "{}.jsonl",
        header["payload"]["id"].as_str().unwrap()
    ));
    append(&file, &[header, turn("t", "gpt-5.5", 1), token(n, 2)]);
}

fn capture(f: &Fixture) -> Value {
    let stats = f.capture();
    assert_eq!(stats["file_errors"], 0, "{stats}");
    assert_eq!(stats["pending_files"], 0, "{stats}");
    stats
}

fn report(f: &Fixture, range: &str, keys: &[&str]) -> Usage {
    let mut db = f.open();
    let tx = db.transaction().unwrap();
    let s = Selection::parse(
        &serde_json::from_value(json!({"range":[range],"project_key":keys})).unwrap(),
        &json!({"timezone":"UTC"}),
        "2026-10-13T12:00:00Z".parse().unwrap(),
    )
    .unwrap();
    summarize(&tx, &s, &usage_account::price_book(&tx).unwrap()).unwrap()
}

fn identity(f: &Fixture, id: &str) -> Value {
    let row:String = f.open().query_row(
        "select json_object('key',p.project_key,'label',p.label,'aliases',json(c.project_aliases_json),
         'repository',c.repository_url,'role',e.usage_role,'cwd',c.cwd)
         from ledger_usage_events e join ledger_generations using(generation_id)
         join ledger_contexts c using(context_id) join ledger_projects p using(project_id)
         where status='trusted' and task_id=?",[id],|r|r.get(0)).unwrap();
    serde_json::from_str(&row).unwrap()
}

#[test]
fn cwd_labels_and_external_subtrees_do_not_inherit_enclosing_git() {
    let f = setup();
    let enclosing = f.home.join("outer");
    origin(&enclosing, "https://example.invalid/team/outer.git");
    let nested = enclosing.join("zz_external_projects/signoz-stack");
    fs::create_dir_all(&nested).unwrap();
    write(&f, meta("windows"), 100);
    write(&f, task("external", &nested, ""), 100);
    capture(&f);
    let windows = identity(&f, "windows");
    assert_eq!(windows["key"], "d:/projects/demo");
    assert_eq!(windows["label"], "Demo");
    let external = identity(&f, "external");
    assert_eq!(external["key"], normalized(&nested));
    assert_eq!(external["label"], "signoz-stack");
}

#[test]
fn nested_checkout_supplies_missing_remote_but_cannot_override_recorded_url() {
    let f = setup();
    let root = f.home.join("Demo");
    let nested = root.join("src/feature");
    fs::create_dir_all(&nested).unwrap();
    origin(&root, "https://example.invalid/Team/From-Cwd.git");
    write(&f, task("nested", &nested, ""), 100);
    write(&f, task("recorded", &root, OLD), 100);
    capture(&f);
    let local = identity(&f, "nested");
    assert_eq!(local["key"], "https://example.invalid/team/from-cwd");
    assert_eq!(local["label"], "from-cwd");
    assert_eq!(local["aliases"], json!([normalized(&nested)]));
    let recorded = identity(&f, "recorded");
    assert_eq!(recorded["key"], OLD);
    assert_eq!(recorded["aliases"], json!([normalized(&root)]));
}

#[test]
fn ssh_and_recorded_https_merge_and_are_selectable_by_checkout_alias() {
    let f = setup();
    let repo = f.home.join("Widget");
    origin(&repo, "git@example.invalid:Fork/Widget.git");
    write(
        &f,
        task("one", &repo, "https://example.invalid/Fork/Widget"),
        100,
    );
    write(&f, task("two", &repo, ""), 75);
    capture(&f);
    assert_eq!(identity(&f, "two")["key"], NEW);
    let alias = normalized(&repo);
    for keys in [vec![], vec![NEW], vec![alias.as_str()]] {
        let usage = report(&f, "all", &keys);
        assert_eq!(usage.projects.len(), 1);
        assert_eq!(usage.projects[NEW].total.total(), 175);
        assert_eq!(usage.all.total.total(), 175);
    }
}

#[test]
fn project_filter_accepts_empty_single_multiple_and_unknown_keys() {
    let f = setup();
    let a = "/repo/first";
    let b = "/repo/second";
    write(&f, task("one", Path::new(a), ""), 100);
    write(&f, task("two", Path::new(b), ""), 75);
    capture(&f);
    for (keys, total) in [(vec![], 175), (vec![a], 100), (vec![a, b], 175)] {
        assert_eq!(report(&f, "all", &keys).all.total.total(), total);
    }
    let missing = report(&f, "all", &["/repo/missing"]);
    assert_eq!(missing.all.total.responses, 0);
    assert!(missing.projects.is_empty());
}

#[test]
fn child_without_git_keeps_raw_cwd_and_inherits_parent_repository() {
    let f = setup();
    let child = Path::new("/repo/child-without-git");
    let parent = "https://example.invalid/team/parent";
    write(&f, task("parent", Path::new("/repo/parent"), parent), 100);
    write(&f, task("child", child, ""), 50);
    capture(&f);
    let row = identity(&f, "child");
    assert_eq!(row["key"], parent);
    assert_eq!(row["label"], "parent");
    assert_eq!(row["repository"], format!("{parent}.git"));
    assert_eq!(row["role"], "subagent");
    assert_eq!(row["cwd"], json!(child));
    assert!(
        row["aliases"]
            .as_array()
            .unwrap()
            .contains(&json!(normalized(child)))
    );
}

#[test]
fn external_child_rolls_into_its_parent_not_the_outer_checkout() {
    let f = setup();
    let outer = f.home.join("outer");
    origin(&outer, "https://example.invalid/team/outer.git");
    let cwd = outer.join("zz_external_projects/widget");
    fs::create_dir_all(&cwd).unwrap();
    write(&f, task("parent", &cwd, NEW), 100);
    write(&f, task("child", &cwd, ""), 75);
    capture(&f);
    let usage = report(&f, "all", &[]);
    assert_eq!(usage.projects.len(), 1);
    assert_eq!(usage.projects[NEW].total.total(), 175);
}

fn primary(f: &Fixture, remote: &str) -> std::path::PathBuf {
    let path = f.home.join("widget");
    origin(&path, &format!("{remote}.git"));
    let git = path.join(".git");
    fs::create_dir_all(git.join("refs/heads")).unwrap();
    fs::write(git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(git.join("refs/heads/main"), format!("{HEAD}\n")).unwrap();
    path
}

fn lineage(f: &Fixture, repo: &Path) {
    let mut parent = task("parent", repo, OLD);
    parent["payload"]["git"]["commit_hash"] = json!(HEAD);
    write(f, parent, 100);
    write(f, task("child", repo, OLD), 50);
}

#[test]
fn verified_head_rebinds_descendants_and_preserves_recorded_alias() {
    let f = setup();
    let repo = primary(&f, NEW);
    lineage(&f, &repo);
    capture(&f);
    let root = identity(&f, "parent");
    assert_eq!(root["key"], NEW);
    assert!(root["aliases"].as_array().unwrap().contains(&json!(OLD)));
    let child = identity(&f, "child");
    assert_eq!(child["key"], NEW);
    assert_eq!(child["repository"], NEW);
    let usage = report(&f, "all", &[]);
    assert_eq!(usage.projects.len(), 1);
    assert_eq!(usage.projects[NEW].total.total(), 150);
}

#[test]
fn unrelated_commit_does_not_authorize_replacement() {
    let f = setup();
    let repo = primary(&f, NEW);
    let mut row = task("unverified", &repo, OLD);
    row["payload"]["git"]["commit_hash"] = json!("f".repeat(40));
    write(&f, row, 100);
    capture(&f);
    let task = identity(&f, "unverified");
    assert_eq!(task["key"], OLD);
    assert_eq!(task["repository"], format!("{OLD}.git"));
    assert!(!task["aliases"].as_array().unwrap().contains(&json!(NEW)));
}

#[test]
fn linked_head_resolves_branch_and_origin_in_the_common_directory() {
    let f = setup();
    let repo = primary(&f, NEW);
    let git = repo.join(".git/worktrees/linked");
    let linked = f.home.join("linked");
    fs::create_dir_all(&git).unwrap();
    fs::create_dir_all(&linked).unwrap();
    fs::write(linked.join(".git"), format!("gitdir: {}\n", git.display())).unwrap();
    fs::write(git.join("commondir"), "../..\n").unwrap();
    fs::write(git.join("HEAD"), "ref: refs/heads/linked\n").unwrap();
    fs::write(repo.join(".git/refs/heads/linked"), HEAD).unwrap();
    lineage(&f, &linked);
    capture(&f);
    let root = identity(&f, "parent");
    assert_eq!(root["key"], NEW);
    assert_eq!(root["repository"], NEW);
}

#[test]
fn selected_child_uses_last_parent_record_index_even_when_time_runs_backward() {
    for reversed in [false, true] {
        let f = setup();
        let path = f.file("parent.jsonl");
        let mut yesterday = token(100, 1);
        yesterday["timestamp"] = json!("2026-10-12T12:00:00Z");
        append(
            &path,
            &[task("parent", Path::new("/repo/first"), OLD), yesterday],
        );
        if reversed {
            let mut earlier = token(110, 2);
            earlier["timestamp"] = json!("2026-10-11T12:00:00Z");
            append(
                &path,
                &[task("parent", Path::new("/repo/last"), NEW), earlier],
            );
        }
        write(&f, task("child", Path::new("/repo/child"), ""), 50);
        capture(&f);
        let expected = if reversed { NEW } else { OLD };
        let all = report(&f, "all", &[]);
        assert_eq!(all.projects[expected].roles[1].total(), 50);
        assert_eq!(capture(&f)["files_reused"], 2);
        let today = report(&f, "today", &[]);
        assert_eq!(today.agents.len(), 1);
        assert_eq!(today.agents["child"].total.total(), 50);
        assert_eq!(today.projects[expected].roles[1].total(), 50);
        assert_eq!(today.all.total.responses, 1);
    }
}

#[test]
fn retained_missing_session_remains_in_the_selected_day() {
    let f = setup();
    write(&f, meta("retained"), 25);
    capture(&f);
    fs::remove_file(f.file("retained.jsonl")).unwrap();
    assert_eq!(capture(&f)["files_missing_retained"], 1);
    let today = report(&f, "today", &[]);
    assert_eq!(today.agents.len(), 1);
    assert_eq!(today.agents["retained"].total.total(), 25);
}
