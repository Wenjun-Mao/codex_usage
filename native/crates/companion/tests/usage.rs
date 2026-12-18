use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use tempfile::TempDir;
use usage_companion::{Companion, CompanionError};
use usage_storage::Jobs;

struct Fixture {
    root: TempDir,
    service: Companion,
    jobs: Jobs,
    settings: Value,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let f = Self {
            root,
            service: Companion::default(),
            jobs: Jobs::default(),
            settings: json!({"timezone":"America/Toronto","auto_project_transitions":true}),
        };
        f.write(include_str!("fixture.sql"));
        f
    }
    fn home(&self) -> &Path {
        self.root.path()
    }
    fn db(&self) -> PathBuf {
        self.home().join(".codex-usage/usage-ledger.sqlite3")
    }
    fn write(&self, sql: &str) {
        let mut db = usage_ledger::open_writer(&self.db()).unwrap();
        let tx = db.transaction().unwrap();
        tx.execute_batch(sql).unwrap();
        usage_ledger::advance(&tx).unwrap();
        tx.commit().unwrap();
    }
    fn get(&self, body: Value) -> Value {
        let v = self
            .service
            .query(self.home(), &self.settings, &body, &self.jobs)
            .unwrap();
        let text = v.to_string();
        for key in [
            "SECRET",
            "last_capture_error",
            "source_state",
            "plan_allowance",
            "file_path",
            "provenance",
            "diagnostics",
            self.home().to_str().unwrap(),
        ] {
            assert!(!text.contains(key), "{key} escaped");
        }
        v
    }
    fn reject(&self, body: Value, code: &str) {
        let e = self
            .service
            .query(self.home(), &self.settings, &body, &self.jobs)
            .unwrap_err();
        let err = e.downcast_ref::<CompanionError>().unwrap();
        assert_eq!(err.code, code);
        assert_eq!(err.to_string(), code);
    }
    fn all(&self) -> Value {
        self.get(json!({"kind":"summary","scope":{"period":"all"}}))
    }
    fn breakdown(&self, dim: &str) -> Value {
        self.get(json!({"kind":"breakdown","dimension":dim,"scope":{"period":"all"}}))
    }
}

fn same(actual: &Value, expected: &Value, path: &str) {
    match (actual, expected) {
        (Value::Number(x), Value::Number(y)) => assert_eq!(x.as_f64(), y.as_f64(), "{path}"),
        (Value::Object(a), Value::Object(b)) => {
            assert_eq!(a.len(), b.len(), "{path}");
            for (k, v) in b {
                same(&a[k], v, &format!("{path}.{k}"))
            }
        }
        (Value::Array(a), Value::Array(b)) => {
            assert_eq!(a.len(), b.len(), "{path}");
            for (i, v) in b.iter().enumerate() {
                same(&a[i], v, &format!("{path}[{i}]"))
            }
        }
        _ => assert_eq!(actual, expected, "{path}"),
    }
}

#[test]
fn reference_projection_and_read_only_permissions() {
    fn thread_safe<T: Send + Sync>() {}
    thread_safe::<Companion>();
    let f = Fixture::new();
    let before = std::fs::read(f.db()).unwrap();
    // Frozen v1 CompanionService results for fixture.sql, without generated_at
    // or the collector-specific project ID. No Python dependency in the suite.
    let expected: Value = serde_json::from_str(include_str!("reference.json")).unwrap();
    let mut summary = f.all();
    assert_eq!(f.all(), summary);
    summary.as_object_mut().unwrap().remove("generated_at");
    let project = &mut summary["data"]["image_groups"]["projects"][0]["project_id"];
    assert_eq!(*project, f.breakdown("project")["data"]["rows"][0]["id"]);
    *project = json!("<issued>");
    same(&summary, &expected["summary"], "summary");
    let allowance = f.get(json!({"kind":"allowance"}));
    same(&allowance["data"], &expected["allowance"], "allowance");
    let health = f.get(json!({"kind":"health"}));
    assert_eq!(health["data"]["coverage"], summary["status"]["coverage"]);
    assert_eq!(health["data"]["capture_running"], false);
    assert_eq!(health["capability"], "private-companion-v1");
    assert_eq!(std::fs::read(f.db()).unwrap(), before);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        assert_eq!(f.db().metadata().unwrap().mode() & 0o777, 0o600);
        assert_eq!(
            f.db().parent().unwrap().metadata().unwrap().mode() & 0o777,
            0o700
        );
    }
}

#[test]
fn opaque_bindings_calendar_and_roles() {
    let f = Fixture::new();
    let all = f.all();
    let catalog = f.get(json!({"kind":"projects"}));
    let projects = f.breakdown("project");
    let selected = &projects["data"]["rows"][0];
    assert_eq!(catalog["data"]["rows"][1]["id"], selected["id"]);
    let id = &selected["id"];
    let filtered = f.get(json!({"kind":"summary","scope":{"period":"all","project_ids":[id,id]}}));
    assert_eq!(filtered["scope"]["project_ids"], json!([id]));
    assert_eq!(filtered["data"]["language"]["usage"], selected["usage"]);
    assert_eq!(filtered["data"]["economics"], selected["economics"]);
    assert_eq!(filtered["data"]["images"]["operation_count"], 1);
    assert_eq!(all["generated_at"], projects["generated_at"]);
    let model = f.breakdown("model");
    let unknown = &model["data"]["rows"][1];
    assert_eq!(unknown["label"], "Unknown model");
    assert_eq!(unknown["api_cost"]["unpriced_tokens"], 100);
    let agents = f.breakdown("agent");
    let a = &agents["data"]["rows"];
    assert_eq!(a[2]["role"], "Subagent");
    assert_eq!(a[2]["root_id"], a[1]["id"]);
    assert_eq!(a[1]["active_days"], 1);
    assert_eq!(f.breakdown("day")["data"]["rows"][0]["id"], "2026-10-05");
    assert_eq!(
        f.breakdown("hour")["data"]["rows"][0]["id"],
        "2026-10-05 12:00"
    );
    f.reject(
        json!({"kind":"summary","scope":{"project_ids":[a[1]["id"]]}}),
        "selection_expired",
    );
    let request = json!({"kind":"summary","scope":filtered["scope"]});
    let other = Fixture::new();
    for (home, service) in [(other.home(), &f.service), (f.home(), &other.service)] {
        let err = service
            .query(home, &f.settings, &request, &f.jobs)
            .unwrap_err();
        assert_eq!(err.to_string(), "selection_expired");
    }
}

#[test]
fn compare_custom_and_replay_preset() {
    let f = Fixture::new();
    let day = |date: &str| json!({"period":"custom","start_date":date,"end_date":date});
    let right = day("2026-10-06");
    let r = f.get(json!({"kind":"compare","left":day("2026-10-05"),"right":right}));
    let c = &r["data"]["changes"]["tokens"];
    assert_eq!(c["left"], 1100);
    assert_eq!(c["right"], 2000);
    assert_eq!(c["delta"], 900);
    assert_eq!(c["percent_change"], 90000. / 1100.);
    let zero = f.get(json!({"kind":"compare","left":day("2026-10-03"),"right":right}));
    assert!(zero["data"]["changes"]["api_cost_usd"]["percent_change"].is_null());
    let today = f.get(json!({"kind":"summary","scope":{"period":"today"}}));
    assert!(today["scope"]["start_date"].is_null());
    assert!(today["resolved_range"]["start_date"].is_string());
    assert_eq!(
        today,
        f.get(json!({"kind":"summary","scope":today["scope"]}))
    );
}

#[test]
fn continuation_pins_revision_and_does_not_reopen_ledger() {
    let f = Fixture::new();
    let first =
        f.get(json!({"kind":"breakdown","scope":{"period":"all"},"limit":1,"metric":"tokens"}));
    let cursor = &first["data"]["next_cursor"];
    let next = json!({"kind":"breakdown","cursor":cursor});
    f.reject(
        json!({"kind":"projects","cursor":cursor}),
        "invalid_request",
    );
    f.reject(
        json!({"kind":"breakdown","cursor":cursor,"limit":2}),
        "invalid_request",
    );
    f.write("delete from ledger_usage_events where event_id=1;");
    let changed = f.all();
    assert_ne!(
        first["status"]["ledger_revision"],
        changed["status"]["ledger_revision"]
    );
    assert_eq!(changed["data"]["language"]["usage"]["total_tokens"], 2100);
    std::fs::rename(f.db(), f.home().join("moved")).unwrap();
    let second = f.get(next);
    assert_eq!(second["snapshot_id"], first["snapshot_id"]);
    assert_eq!(second["status"], first["status"]);
    assert_eq!(second["data"]["rows"][0]["usage"]["total_tokens"], 1100);
    assert!(second["data"]["next_cursor"].is_null());
    assert!(!f.db().exists());
}

#[test]
fn same_revision_does_not_mask_status_or_file_replacement() {
    let f = Fixture::new();
    let original = f.all();
    {
        let db = usage_ledger::open_writer(&f.db()).unwrap();
        db.execute_batch(
            "update capture_runs set outcome='success';
            update ledger_sources set is_stale=1;",
        )
        .unwrap();
    }
    let changed = f.all();
    assert_eq!(
        changed["status"]["ledger_revision"],
        original["status"]["ledger_revision"]
    );
    assert_eq!(changed["status"]["last_capture_outcome"], "success");
    assert_eq!(changed["status"]["coverage"]["complete"], false);
    assert!(!changed.to_string().contains("source_state"));

    let replacement = Fixture::new();
    {
        let db = usage_ledger::open_writer(&replacement.db()).unwrap();
        db.execute_batch(
            "update ledger_usage_events set input_tokens=input_tokens+1,
            total_tokens=total_tokens+1 where event_id=1;",
        )
        .unwrap();
    }
    std::fs::rename(f.db(), f.home().join("old")).unwrap();
    std::fs::rename(replacement.db(), f.db()).unwrap();
    let current = f.all();
    assert_eq!(current["status"], original["status"]);
    assert_eq!(current["data"]["language"]["usage"]["total_tokens"], 3101);
}

#[cfg(unix)]
#[test]
fn reader_rejects_symlink_even_for_warm_results() {
    let f = Fixture::new();
    let _ = f.all();
    let secret = f.home().join("SECRET");
    std::fs::rename(f.db(), &secret).unwrap();
    std::os::unix::fs::symlink(&secret, f.db()).unwrap();
    let e = f
        .service
        .query(
            f.home(),
            &f.settings,
            &json!({"kind":"summary","scope":{"period":"all"}}),
            &f.jobs,
        )
        .unwrap_err();
    assert_eq!(format!("{e:?}"), "query_failed");
}

#[test]
fn strict_inputs_and_safe_errors() {
    let f = Fixture::new();
    for q in [
        json!(null),
        json!({"kind":["summary"]}),
        json!({"kind":"delete"}),
        json!({"kind":"summary","scope":null}),
        json!({"kind":"summary","scope":{"project_ids":vec!["x";101]}}),
        json!({"kind":"summary","scope":{"period":"custom","start_date":"2026-02-29","end_date":"2026-03-10"}}),
        json!({"kind":"summary","scope":{"period":"today","start_date":"2026-02-01"}}),
        json!({"kind":"breakdown","metric":"credits"}),
        json!({"kind":"breakdown","dimension":"sql"}),
        json!({"kind":"compare","left":{}}),
        json!({"kind":"health","path":"SECRET"}),
        json!({"kind":"allowance","scope":{}}),
        json!({"kind":"capture","scope":{}}),
        json!({"kind":"projects","limit":0}),
        json!({"kind":"breakdown","limit":true}),
        json!({"kind":"projects","limit":101}),
        json!({"kind":"projects","limit":10.0}),
    ] {
        f.reject(q, "invalid_request")
    }
    f.reject(json!({"kind":"capture"}), "action_unavailable");
    f.reject(
        json!({"kind":"projects","cursor":"SECRET"}),
        "snapshot_expired",
    );
    f.reject(
        json!({"kind":"summary","scope":{"project_ids":["SECRET"]}}),
        "selection_expired",
    );
    let absent = f.home().join("SECRET");
    let err = f
        .service
        .query(&absent, &f.settings, &json!({"kind":"health"}), &f.jobs)
        .unwrap_err();
    assert_eq!(format!("{err:?}"), "query_failed");
    assert!(!absent.exists());
}
