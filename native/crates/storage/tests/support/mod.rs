use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use tempfile::TempDir;

pub fn home() -> TempDir {
    let temp = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    fs::create_dir(temp.path().join("sessions")).unwrap();
    temp
}

pub fn task(home: &Path, name: &str, payload: Value) -> PathBuf {
    let path = home.join(format!("{name}.jsonl"));
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        &path,
        format!("{}\n", json!({"type":"session_meta","payload":payload})),
    )
    .unwrap();
    path
}

pub fn append(path: &Path, bytes: impl AsRef<[u8]>) {
    fs::OpenOptions::new()
        .append(true)
        .open(path)
        .unwrap()
        .write_all(bytes.as_ref())
        .unwrap();
}

pub fn db(home: &Path) -> PathBuf {
    home.join(".codex-usage/storage-diagnostics.sqlite3")
}
