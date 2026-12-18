use crate::paths;
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    env,
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
};

// The parser's filename and the schema_meta version are independent.
const CACHE_NAMES: [&str; 2] = ["usage-cache-v9.sqlite3", "usage-cache-v8.sqlite3"];

#[derive(Serialize)]
pub struct Cache {
    pub path: String,
    pub digest: String,
    pub source_kind: &'static str,
    #[serde(skip)]
    pub db: Connection,
    // Drop the connection before cleaning up its private WAL and SHM.
    #[serde(skip)]
    _copy: tempfile::TempDir,
}

fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(suffix);
    s.into()
}

// Hash exactly the byte stream installed in the private snapshot, including
// explicit absent WALs. Never open SQLite on the original or copy its SHM.
fn digest(root: &Path, path: &Path, target: Option<&Path>) -> Result<String> {
    paths::inspect(root, &sidecar(path, "-shm"), false)?;
    let journal = paths::inspect(root, &sidecar(path, "-journal"), false)?;
    ensure!(
        journal.is_none_or(|m| m.len() == 0),
        "legacy cache has a rollback journal"
    );
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 256 * 1024];
    for (label, suffix) in [("main", ""), ("wal", "-wal")] {
        hash.update(label);
        let source = sidecar(path, suffix);
        if paths::inspect(root, &source, false)?.is_none() {
            ensure!(!suffix.is_empty(), "legacy cache disappeared");
            hash.update(b"\0missing");
            continue;
        }
        let (mut input, _) = paths::read(root, &source)?;
        let length = input.metadata()?.len();
        hash.update(format!("\0present\0{length}\0"));
        let mut destination = target
            .map(|p| File::create_new(sidecar(p, suffix)))
            .transpose()?;
        let mut remaining = length;
        while remaining > 0 {
            let size = remaining.min(buffer.len() as u64) as usize;
            input.read_exact(&mut buffer[..size])?;
            hash.update(&buffer[..size]);
            if let Some(out) = &mut destination {
                out.write_all(&buffer[..size])?;
            }
            remaining -= size as u64;
        }
        ensure!(
            input.metadata()?.len() == length,
            "legacy cache changed while reading"
        );
    }
    Ok(hex::encode(hash.finalize()))
}

impl Cache {
    pub fn verify(&self, root: &Path) -> Result<()> {
        ensure!(
            self.digest == digest(root, Path::new(&self.path), None)?,
            "legacy cache changed while it was being read"
        );
        Ok(())
    }

    fn load(root: &Path, path: &Path, source_kind: &'static str) -> Result<Option<Self>> {
        let copy = tempfile::Builder::new()
            .prefix(".legacy-")
            .tempdir_in(root)?;
        let snapshot = copy.path().join("cache.sqlite3");
        let digest = digest(root, path, Some(&snapshot))?;
        let db = Connection::open_with_flags(
            snapshot,
            OpenFlags::SQLITE_OPEN_READ_ONLY
                | OpenFlags::SQLITE_OPEN_NOFOLLOW
                | OpenFlags::SQLITE_OPEN_PRIVATE_CACHE,
        )?;
        db.execute_batch(
            "pragma trusted_schema=off; pragma query_only=on; pragma temp_store=memory;",
        )?;
        let ordinary = db
            .prepare(
                "select 1 from sqlite_schema where type='table'
            and name='schema_meta' and rootpage>0",
            )
            .and_then(|mut stmt| stmt.exists([]));
        match ordinary {
            Ok(true) => (),
            Ok(false) => return Ok(None),
            Err(error) if error.sqlite_error_code() == Some(rusqlite::ErrorCode::NotADatabase) => {
                return Ok(None);
            }
            Err(error) => return Err(error.into()),
        }
        let version = db
            .query_row(
                "select cast(value as text) from schema_meta where key='schema_version'",
                [],
                |r| r.get::<_, String>(0),
            )
            .optional()?;
        if version.as_deref() != Some("8") {
            return Ok(None);
        }
        ensure!(!db.prepare("select 1 from sqlite_schema where lower(name) in ('ledger_meta','ledger_generations')
            or (lower(name) in ('files','usage_records','session_metadata','parser_checkpoints','transition_candidates','image_operations','project_transitions')
            and (type!='table' or rootpage<=0))")?.exists([])?,"not a standalone parser cache");
        let path = path.to_str().context("cache path is not UTF-8")?.to_owned();
        Ok(Some(Self {
            path,
            digest,
            source_kind,
            db,
            _copy: copy,
        }))
    }
}

fn editor_roots(root: &Path) -> Vec<PathBuf> {
    // Never fall back to the host profile. Only accept an explicitly sandboxed
    // process profile, otherwise the sandbox itself is the dummy user.
    let dummy = |var: &str| {
        env::var_os(var)
            .map(PathBuf::from)
            .filter(|p| p.starts_with(root))
    };
    let home = dummy("HOME").unwrap_or_else(|| root.to_owned());
    if cfg!(target_os = "macos") {
        vec![home.join("Library/Application Support")]
    } else if cfg!(windows) {
        vec![dummy("APPDATA").unwrap_or_else(|| home.join("AppData/Roaming"))]
    } else {
        vec![dummy("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config"))]
    }
}

pub fn discover(root: &Path, home: &Path) -> Result<Vec<Cache>> {
    let canonical_root = paths::canonical_root(root)?;
    let mut paths = vec![];
    if let Some(raw) = env::var_os("CODEX_USAGE_LEGACY_CACHE_PATHS").filter(|s| !s.is_empty()) {
        for path in env::split_paths(&raw) {
            if !path.as_os_str().is_empty() {
                paths.push((path, "override"))
            }
        }
    }
    let mut location = |dir: PathBuf, kind| {
        paths.extend(CACHE_NAMES.map(|name| (dir.join(name), kind)));
    };
    location(home.join(".codex-usage-cache"), "codex-home");
    for base in editor_roots(root) {
        for (name, dir) in [
            ("VS Code", "Code"),
            ("VS Code Insiders", "Code - Insiders"),
            ("VSCodium", "VSCodium"),
        ] {
            if dir == "Code - Insiders" && !cfg!(any(target_os = "macos", windows)) {
                continue;
            }
            location(
                base.join(dir)
                    .join("User/globalStorage/wenjun-mao.codex-usage-dashboard/cache"),
                name,
            );
        }
    }
    let mut seen = HashSet::new();
    let mut caches = vec![];
    for (path, kind) in paths {
        ensure!(
            !path
                .components()
                .any(|p| p.as_os_str().eq_ignore_ascii_case(".codex-usage")),
            "ledger state is not a parser cache"
        );
        if paths::inspect(root, &path, false)?.is_none() {
            continue;
        }
        let canonical = path.canonicalize()?;
        let tail = canonical
            .strip_prefix(&canonical_root)
            .context("cache outside sandbox")?;
        // Compare like prefixes, then keep the profile spelling for subsequent
        // guarded reads, precedence choices and audit identity.
        let path = root.join(tail);
        ensure!(
            path.canonicalize()? == canonical,
            "cache changed during discovery"
        );
        if seen.insert(canonical)
            && let Some(cache) = Cache::load(root, &path, kind)?
        {
            caches.push(cache);
        }
    }
    caches.sort_by_cached_key(|c| c.path.to_lowercase());
    Ok(caches)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_keeps_the_admitted_root_spelling() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        let home = root.join("home");
        let dir = home.join(".codex-usage-cache");
        std::fs::create_dir_all(&dir)?;
        Connection::open(dir.join(CACHE_NAMES[0]))?.execute_batch(
            "create table schema_meta(key,value);
             insert into schema_meta values('schema_version','8')",
        )?;
        let check = |root: &Path| -> Result<()> {
            let home = root.join("home");
            paths::ledger(root, &home)?;
            let caches = discover(root, &home)?;
            assert_eq!(caches.len(), 1);
            assert_eq!(
                Path::new(&caches[0].path),
                home.join(".codex-usage-cache").join(CACHE_NAMES[0])
            );
            caches[0].verify(root)?;
            assert!(paths::ledger(root, &root.with_file_name("sibling")).is_err());
            Ok(())
        };
        check(&root)?;
        #[cfg(windows)]
        {
            let plain = root.to_str().unwrap().strip_prefix(r"\\?\").unwrap();
            check(Path::new(plain))?;
        }
        #[cfg(unix)]
        {
            let alias = root.join("alias");
            std::os::unix::fs::symlink(&home, &alias)?;
            assert!(paths::canonical_root(&alias).is_err());
        }
        Ok(())
    }

    #[test]
    fn changes_after_discovery_fail_verification() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().canonicalize()?;
        let path = root.join("legacy.sqlite3");
        Connection::open(&path)?.execute_batch(
            "create table schema_meta(key,value);
            insert into schema_meta values('schema_version','8')",
        )?;
        let cache = Cache::load(&root, &path, "override")?.unwrap();
        cache.verify(&root)?;
        let db = Connection::open(&path)?;
        db.execute_batch("pragma journal_mode=wal;insert into schema_meta values('change','1')")?;
        assert!(cache.verify(&root).is_err());
        assert_eq!(
            cache
                .db
                .query_row("select count(*) from schema_meta", [], |r| r
                    .get::<_, i64>(0))?,
            1
        );
        Ok(())
    }
}
