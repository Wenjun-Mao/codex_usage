//! Only the fixed, pre-existing managed state. No collector startup, settings,
//! source discovery or recovery. Never create sidecars for an idle ledger.
use crate::{saved, wire};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags};
use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
    time::SystemTime,
};

const MAIN: &str = "usage-ledger.sqlite3";
type Id = (u64, u64);

#[derive(PartialEq, Eq)]
struct File {
    id: Id,
    length: u64,
    modified: SystemTime,
    #[cfg(unix)]
    changed: (i64, i64),
}

fn inspect(path: &Path, dir: bool, private: bool) -> Result<Option<File>> {
    let m = match path.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        result => result?,
    };
    ensure!(
        if dir { m.is_dir() } else { m.is_file() },
        "unexpected file type"
    );
    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt;
    #[cfg(unix)]
    let id = {
        let forbidden = if private { 0o7077 } else { 0o1022 };
        // SAFETY: geteuid has no preconditions.
        ensure!(
            m.uid() == unsafe { libc::geteuid() }
                && (dir || m.nlink() == 1)
                && m.mode() & forbidden == 0,
            "shared or foreign state"
        );
        (m.dev(), m.ino())
    };
    #[cfg(windows)]
    let id = { super::windows::inspect(path, dir, private)? };
    Ok(Some(File {
        id,
        length: m.len(),
        modified: m.modified()?,
        #[cfg(unix)]
        changed: (m.ctime(), m.ctime_nsec()),
    }))
}

fn directory(path: &Path, private: bool) -> Result<Id> {
    let dir = inspect(path, true, private)?.context("missing collector directory")?;
    for name in [".codex-usage-sandbox", ".codex-usage-profile"] {
        ensure!(
            matches!(path.join(name).symlink_metadata(), Err(e) if e.kind() == ErrorKind::NotFound),
            "not a managed account"
        );
    }
    Ok(dir.id)
}

#[derive(PartialEq, Eq)]
enum Database {
    Idle(File),
    Wal { main: Id, wal: Id, shm: Id },
}

#[derive(PartialEq, Eq)]
struct State {
    dirs: [Id; 3],
    path: PathBuf,
    receipt: File,
    db: Database,
}

impl State {
    fn check(root: &Path) -> Result<Self> {
        let home = root.join(".codex");
        let state = home.join(".codex-usage");
        let dirs = [
            directory(root, false)?,
            directory(&home, false)?,
            directory(&state, true)?,
        ];
        let path = state.join(MAIN);
        let main = inspect(&path, false, true)?.context("missing ledger")?;
        ensure!(
            main.length >= 100 && usage_profile::canonical(&path)? == path,
            "invalid ledger"
        );
        let receipt = inspect(&state.join(usage_ledger::ROLLOUT_RECEIPT), false, true)?
            .context("missing adoption")?;
        ensure!((1..=4096).contains(&receipt.length), "invalid receipt");
        let sidecar = |suffix: &str| inspect(&state.join(format!("{MAIN}-{suffix}")), false, true);
        ensure!(sidecar("journal")?.is_none(), "rollback journal present");
        let db = match (sidecar("wal")?, sidecar("shm")?) {
            (None, None) => Database::Idle(main),
            (Some(wal), Some(shm)) if shm.length >= 32768 => Database::Wal {
                main: main.id,
                wal: wal.id,
                shm: shm.id,
            },
            _ => anyhow::bail!("incomplete WAL"),
        };
        Ok(Self {
            dirs,
            path,
            receipt,
            db,
        })
    }
}

// SQLite's ordinary read-only open can still create WAL sidecars or repair
// the shared index. Never ignore a WAL: immutable is only for the sidecar-
// free case, with the main-file stamp and sidecar absence rechecked.
fn reader(state: &State) -> Result<Connection> {
    use std::fmt::Write;
    let name = state.path.to_str().context("invalid ledger path")?;
    #[cfg(windows)]
    let name = format!("/{}", name.replace('\\', "/"));
    let mut uri = String::from("file:");
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || b"/.-_:".contains(&b) {
            uri.push(char::from(b));
        } else {
            write!(uri, "%{b:02X}")?;
        }
    }
    uri.push_str(match state.db {
        Database::Idle(_) => "?mode=ro&immutable=1",
        Database::Wal { .. } => "?mode=ro&readonly_shm=1",
    });
    let db = Connection::open_with_flags(
        uri,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NOFOLLOW
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_PRIVATE_CACHE,
    )?;
    db.execute_batch(
        "pragma query_only=on; pragma trusted_schema=off;
         pragma foreign_keys=on; pragma temp_store=memory",
    )?;
    Ok(db)
}

pub(super) fn read(root: &Path) -> Result<wire::Export> {
    let state = State::check(root)?;
    let mut db = reader(&state)?;
    let tx = db.transaction()?;
    let id = usage_ledger::file_identity(&tx)?;
    ensure!(State::check(root)? == state, "ledger replaced");
    usage_ledger::verify_managed_reader(&tx, &state.path)?;
    let data = saved::capture(&tx)?;
    ensure!(
        State::check(root)? == state && usage_ledger::file_identity(&tx)? == id,
        "managed ledger changed"
    );
    tx.commit()?;
    Ok(data)
}
