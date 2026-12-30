#![cfg(all(
    feature = "private-dashboard",
    any(target_os = "macos", target_os = "linux")
))]
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};
use usage_ledger::{CollectorLock, ROLLOUT_RECEIPT, open_reader, open_writer};

const BIN: &str = "codex-usage-private";
const FILE: &str = "usage-ledger.sqlite3";
const MAC: &str = "snapshot-11111111111111111111111111111111";
const NEXT: &str = "snapshot-22222222222222222222222222222222";
const FLEET: &str = "fleet-33333333333333333333333333333333";

fn mkdir(p: &Path) -> Result<()> {
    fs::create_dir(p)?;
    Ok(fs::set_permissions(p, fs::Permissions::from_mode(0o700))?)
}

struct Fixture {
    _tmp: tempfile::TempDir,
    host: PathBuf,
    source: PathBuf,
    pin: Value,
}

impl Fixture {
    fn install() -> Result<Self> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let host = root.join("private host");
        let state = host.join("state");
        let parent = root.join(".codex-usage");
        for dir in [
            &host,
            &state,
            &state.join(MAC),
            &state.join(NEXT),
            &state.join(FLEET),
            &parent,
        ] {
            mkdir(dir)?;
        }
        let source = parent.join(FILE);
        let exe = host.join(BIN);
        fs::copy(env!("CARGO_BIN_EXE_codex-usage-private"), &exe)?;
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o700))?;
        let pin = json!({"version":1, "peers":["remote-a","remote-b"], "ledger":source,
            "sha256":format!("{:x}", Sha256::digest(fs::read(&exe)?))});
        let fixture = Self {
            _tmp: tmp,
            host,
            source,
            pin,
        };
        fixture.configure(&fixture.pin)?;
        Ok(fixture)
    }

    fn configure(&self, pin: &Value) -> Result<()> {
        let path = self.host.join("native.json");
        fs::write(&path, serde_json::to_vec(pin)?)?;
        Ok(fs::set_permissions(
            &path,
            fs::Permissions::from_mode(0o600),
        )?)
    }

    fn send(&self, body: &[u8]) -> Result<Output> {
        let mut child = Command::new(self.host.join(BIN))
            .current_dir(&self.host)
            .env_clear()
            .env("PATH", self.host.join("no-interpreters"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let _ = child.stdin.take().unwrap().write_all(body);
        Ok(child.wait_with_output()?)
    }

    fn request(&self, body: Value) -> Result<Value> {
        let out = self.send(&serde_json::to_vec(&body)?)?;
        ensure!(
            out.status.success(),
            "request failed: {}",
            body["operation"]
        );
        ensure!(out.stderr.is_empty());
        Ok(serde_json::from_slice(&out.stdout)?)
    }

    fn refuses(&self, body: Value) -> Result<()> {
        let out = self.send(&serde_json::to_vec(&body)?)?;
        ensure!(!out.status.success() && out.stdout.is_empty());
        ensure!(out.stderr == b"private worker refused the request\n");
        Ok(())
    }

    fn lock(&self) -> Result<CollectorLock> {
        Ok(CollectorLock::try_acquire(self.source.parent().unwrap())?.unwrap())
    }
}

#[test]
fn a_changed_device_invalidates_snapshot_reuse_even_with_identical_ledger_facts() -> Result<()> {
    let f = Fixture::install()?;
    let owner = f.lock()?;
    let (_db, _refresh) = owner.startup_managed()?;
    let first = f.request(json!({"operation":"backup","generation":MAC}))?;
    let current = &first["signature"];
    assert_eq!(current.as_array().unwrap().len(), 5);
    let mut prior = current.clone();
    prior[0] = json!(current[0].as_u64().unwrap() ^ 1);

    let backup = |signature: &Value| {
        f.request(json!({"operation":"backup","generation":NEXT,"prior":signature}))
    };
    let snapshot = f.host.join("state").join(NEXT).join(".codex-usage");
    assert_eq!(backup(current)?["unchanged"], true);
    assert!(!snapshot.exists());
    assert_eq!(backup(&prior)?["signature"], *current);
    let copy = open_reader(&snapshot.join(FILE))?;
    assert_eq!(usage_ledger::revision(&copy)?, current[2].as_i64().unwrap());
    Ok(())
}

#[test]
fn live_reader_requires_adoption_and_keeps_detached_snapshot_usable() -> Result<()> {
    let f = Fixture::install()?;
    let copy = json!({"operation":"backup","generation":MAC});
    drop(open_writer(&f.source)?);
    f.refuses(copy.clone())?;
    let owner = f.lock()?;
    let (db, _refresh) = owner.startup_managed()?;
    let marker = f.source.with_file_name(ROLLOUT_RECEIPT);
    let moved = marker.with_extension("away");
    fs::rename(&marker, &moved)?;
    f.refuses(copy.clone())?;
    fs::rename(&moved, &marker)?;
    let result = f.request(copy)?;
    let signature = &result["signature"];
    assert_eq!(
        signature[3],
        "audio-bound-v2:0c0f30ddeec98cf73aaa2362c891575307f68c6cb6cd6d72d540cf46a803035d"
    );
    let again = json!({"operation":"backup","generation":NEXT,"prior":signature});
    assert_eq!(f.request(again.clone())?["unchanged"], true);
    assert!(
        !f.host
            .join("state")
            .join(NEXT)
            .join(".codex-usage")
            .exists()
    );
    let tx = db.unchecked_transaction()?;
    usage_ledger::audio::install(&tx)?;
    tx.execute(
        "insert into ledger_meta values ('audio_coverage_v1',?)",
        [r#"{"status":"partial"}"#],
    )?;
    tx.commit()?;
    let next = f.request(again)?;
    assert_eq!(signature[2], next["signature"][2]);
    assert_ne!(signature[3], next["signature"][3]);
    let stamp = f.request(json!({"operation":"audio-stamp","generation":NEXT}))?;
    assert_eq!(next["signature"][3], stamp["audioStamp"]);
    assert_eq!(
        db.query_row("select count(*) from rendered_reports", [], |r| r
            .get::<_, i64>(0))?,
        0
    );
    drop(db);
    drop(_refresh);
    drop(owner);
    fs::rename(&f.source, f.source.with_extension("gone"))?;
    let q = json!({"operation":"query","generation":NEXT,"path":"/v1/report?range=today"});
    let report = f.request(q.clone())?;
    assert!(report["html"].is_string());
    assert_eq!(f.request(q)?["cache_hit"], true);
    f.refuses(json!({"operation":"backup","generation":MAC}))?;
    let copy = f
        .host
        .join("state")
        .join(MAC)
        .join(".codex-usage")
        .join(FILE);
    let rd = open_reader(&copy)?;
    let tx = rd.unchecked_transaction()?;
    assert!(usage_ledger::verify_managed_reader(&tx, &copy).is_err());
    Ok(())
}

#[test]
fn recovery_only_updates_invalidate_the_detached_snapshot() -> Result<()> {
    for (key, value) in [
        ("image_backfill_state_v1", r#"{"status":"complete"}"#),
        ("speed_revision", "87"),
    ] {
        let f = Fixture::install()?;
        let owner = f.lock()?;
        let (db, _refresh) = owner.startup_managed()?;
        let changes = db.total_changes();
        let prior = f.request(json!({"operation":"backup","generation":MAC}))?;
        let signature = &prior["signature"];
        assert_eq!(signature.as_array().unwrap().len(), 5);
        assert!(signature[4].as_str().unwrap().starts_with("coverage-v1:"));
        let request = json!({"operation":"backup","generation":NEXT,"prior":signature});
        assert_eq!(f.request(request.clone())?["unchanged"], true);
        db.execute(
            "insert into ledger_meta(key,value) values (?,?)
             on conflict(key) do update set value=excluded.value",
            [key, value],
        )?;
        let next = f.request(request)?;
        assert_eq!(
            &signature.as_array().unwrap()[..4],
            &next["signature"].as_array().unwrap()[..4]
        );
        assert_ne!(signature[4], next["signature"][4]);
        for (name, expected) in [(MAC, signature), (NEXT, &next["signature"])] {
            let stamp = f.request(json!({"operation":"audio-stamp","generation":name}))?;
            assert_eq!(expected[3], stamp["audioStamp"]);
            assert_eq!(expected[4], stamp["coverageStamp"]);
        }
        assert_eq!(db.total_changes(), changes + 1);
    }
    Ok(())
}

#[test]
fn installation_and_path_checks_fail_closed() -> Result<()> {
    let f = Fixture::install()?;
    let check = json!({"operation":"health"});
    assert_eq!(f.request(check.clone())?["ready"], true);
    let mut pin = f.pin.clone();
    for (field, value) in [
        ("sha256", json!("0".repeat(64))),
        ("peers", json!(["remote-b", "remote-a"])),
        ("version", json!(2)),
        ("ledger", json!(f.host.join("state").join(FILE))),
    ] {
        pin[field] = value;
        f.configure(&pin)?;
        f.refuses(check.clone())?;
        pin = f.pin.clone();
    }
    f.configure(&pin)?;
    for body in [
        json!({"operation":"backup","generation":MAC,"source":"/tmp/other"}),
        json!({"operation":"merge","folder":FLEET,"name":"../remote-a"}),
        json!({"operation":"merge","folder":"../private","name":"remote-b"}),
        json!({"operation":"merge","folder":FLEET,"name":"all","mac":"../local"}),
        json!({"operation":"query","generation":MAC,"path":"/v1/capture"}),
        json!({"operation":"capture-receipt","generation":"../snapshot-11111111111111111111111111111111"}),
    ] {
        f.refuses(body)?;
    }
    let mut big = check.to_string().into_bytes();
    big.resize(256 * 1024 + 1, b' ');
    assert!(!f.send(&big)?.status.success());
    let mut fixture = f.pin.clone();
    fixture["fixture"] = true.into();
    f.configure(&fixture)?;
    drop(open_writer(&f.source)?);
    let real = f.source.with_extension("real");
    fs::rename(&f.source, &real)?;
    symlink(&real, &f.source)?;
    f.refuses(json!({"operation":"backup","generation":MAC}))?;
    fs::remove_file(&f.source)?;
    fs::rename(real, &f.source)?;
    let backup = f.request(json!({"operation":"backup","generation":MAC}))?;
    assert_eq!(
        backup["signature"][3],
        "audio-bound-v2:f8d047e424b1ef9f6fb16b06858082888acf1ef7edfae83a7451b3950ab7bc5f"
    );
    let owner = f.lock()?;
    drop(owner.startup_managed()?);
    f.refuses(json!({"operation":"backup","generation":NEXT}))?;
    Ok(())
}
