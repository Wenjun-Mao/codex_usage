use serde_json::{Value, json};
use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
};
use tempfile::TempDir;

pub struct Fixture {
    pub dir: TempDir,
    pub home: PathBuf,
}

impl Fixture {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let home = usage_profile::canonical(dir.path()).unwrap().join("codex");
        let marker = dir.path().join(".codex-usage-sandbox");
        fs::write(&marker, b"codex-usage-test-v1\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
            fs::set_permissions(marker, fs::Permissions::from_mode(0o600)).unwrap();
        }
        fs::create_dir_all(home.join("sessions")).unwrap();
        Self { dir, home }
    }

    pub fn file(&self, id: &str, archived: bool) -> PathBuf {
        self.home
            .join(if archived {
                "archived_sessions"
            } else {
                "sessions"
            })
            .join(format!("{id}.jsonl"))
    }

    pub fn seed(&self, id: &str, cwd: &str, count: i64, archived: bool) {
        let path = self.file(id, archived);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let rows = [
            json!({"timestamp":"2026-04-29T10:00:00Z","type":"session_meta",
                "payload":{"id":id,"cwd":cwd,"timestamp":"2026-04-29T10:00:00Z"}}),
            turn("t1", "gpt-5.5"),
            token("2026-04-29T10:00:02Z", count),
        ];
        write(&path, &rows);
    }

    pub fn run(&self, args: &[&str]) -> (i32, String, String) {
        let mut argv = vec![
            "codex-usage".into(),
            "--codex-home".into(),
            self.home.as_os_str().to_owned(),
        ];
        argv.extend(args.iter().map(OsString::from));
        invoke(argv, Some(self.dir.path()))
    }

    pub fn ok(&self, args: &[&str]) -> String {
        let (code, out, err) = self.run(args);
        assert_eq!(code, 0, "{args:?}: {err}");
        out
    }

    pub fn json(&self, args: &[&str]) -> Value {
        serde_json::from_str(&self.ok(args)).unwrap()
    }
}

pub fn invoke(args: Vec<OsString>, root: Option<&Path>) -> (i32, String, String) {
    let (mut out, mut err) = (vec![], vec![]);
    let code = usage_cli::run_with_io(args, root, &mut out, &mut err).unwrap();
    (
        code,
        String::from_utf8(out).unwrap(),
        String::from_utf8(err).unwrap(),
    )
}

pub fn write(path: &Path, rows: &[Value]) {
    fs::write(
        path,
        rows.iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n"),
    )
    .unwrap();
}

pub fn turn(id: &str, model: &str) -> Value {
    json!({"type":"turn_context","timestamp":"2026-04-29T10:00:01Z","payload":{"turn_id":id,"model":model}})
}

pub fn token(time: &str, count: i64) -> Value {
    json!({"type":"event_msg","timestamp":time,"payload":{"type":"token_count","info":{
        "total_token_usage":{"input_tokens":count,"cached_input_tokens":0,"output_tokens":0,
            "reasoning_output_tokens":0,"total_tokens":count}
    }}})
}

pub fn priced(f: &Fixture) {
    let mut event = token("2026-04-29T10:00:02Z", 120);
    event["payload"]["info"]["total_token_usage"] = json!({"input_tokens":100,"cached_input_tokens":25,
        "cache_write_input_tokens":10,"output_tokens":20,"reasoning_output_tokens":5,"total_tokens":120});
    write(
        &f.file("session-1", false),
        &[
            json!({"timestamp":"2026-04-29T10:00:00Z","type":"session_meta","payload":{
            "id":"session-1","cwd":"/repo/demo","git":{"repository_url":"https://github.com/example/demo.git"}}}),
            turn("turn-1", "gpt-5.5"),
            event,
        ],
    );
}

pub fn moved(f: &Fixture) {
    let cwd = usage_profile::canonical(f.dir.path())
        .unwrap()
        .join("moved");
    fs::create_dir_all(cwd.join(".git")).unwrap();
    fs::write(
        cwd.join(".git/config"),
        "[remote \"origin\"]\n url = https://github.com/example/moved.git\n",
    )
    .unwrap();
    write(
        &f.file("thread-1", false),
        &[
            json!({"timestamp":"2026-04-29T10:00:00Z","type":"session_meta","payload":{
            "id":"thread-1","cwd":"/repo/start","git":{"repository_url":"https://github.com/example/start.git"}}}),
            turn("turn-1", "gpt-5.5"),
            token("2026-04-29T10:00:02Z", 100),
            json!({"type":"response_item","timestamp":"2026-04-29T10:05:00Z","payload":{
            "type":"function_call","arguments":json!({"workdir":cwd}).to_string()}}),
            turn("turn-2", "gpt-5.5"),
            token("2026-04-29T10:10:02Z", 300),
        ],
    );
}
