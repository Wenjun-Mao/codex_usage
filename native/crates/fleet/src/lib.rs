//! Offline fleet v1. Readers use a private, initialized profile. Explicit
//! copy and merge inputs must be quiescent. No home discovery or remote commands.
mod audio;
pub use audio::audio_stamp;
#[cfg(feature = "managed-export")]
pub mod managed_export;
mod saved;

pub fn run(args: Vec<std::ffi::OsString>) -> anyhow::Result<i32> {
    if args.len() == 4 && args[1..] == ["export", "--saved", "--gzip"] {
        return saved::send();
    }
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        offline::run(args)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    anyhow::bail!("expected fleet export --saved --gzip")
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod import;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod merge;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub use merge::build_private as merge_private;
mod projection;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod sandbox;
mod validate;
mod wire;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub use offline::{export, merge, write_export};
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod offline {
    use super::{projection, sandbox, wire};
    use anyhow::{Context, Result, ensure};
    use flate2::{Compression, GzBuilder};
    use serde::Serialize;
    use serde_json::Value;
    use std::{
        ffi::OsString,
        io::{self, Write},
        path::Path,
    };

    fn project<T>(
        database: &Path,
        identities: bool,
        f: impl FnOnce(&Payload) -> Result<T>,
    ) -> Result<T> {
        let guard = sandbox::Sandbox::get()?;
        let temp = guard.scratch()?;
        let copy = guard.copy_db(database, &temp)?;
        let mut db = usage_ledger::open_reader(copy.path())?;
        db.execute_batch("pragma temp_store=memory;")?;
        let tx = db.transaction()?;
        projection::check_db(&tx)?;
        let data = if identities {
            Payload::Identities(projection::Identities::from_db(&tx)?)
        } else {
            Payload::Export(Box::new(projection::export(&tx)?))
        };
        tx.commit()?;
        f(&data)
    }

    #[derive(serde::Serialize)]
    #[serde(untagged)]
    enum Payload {
        Identities(projection::Identities),
        Export(Box<wire::Export>),
    }

    fn private<T>(result: Result<T>) -> Result<T> {
        // Do not surface serde unknown keys, SQL text, or filesystem paths.
        result.map_err(|_| {
            anyhow::anyhow!("fleet operation refused: check sandbox, inputs and destination")
        })
    }

    /// Return the versioned projection or the four sorted identity sets.
    pub fn export(database: &Path, identities: bool) -> Result<Value> {
        private(project(database, identities, |data| {
            Ok(serde_json::to_value(data)?)
        }))
    }

    /// Write ASCII JSON, optionally gzip encoded, after validating the projection.
    pub fn write_export(
        database: &Path,
        identities: bool,
        gzip: bool,
        out: impl Write,
    ) -> Result<()> {
        private(project(database, identities, |data| {
            let mut out = io::BufWriter::new(out);
            if gzip {
                let mut stream = GzBuilder::new()
                    .mtime(0)
                    .write(&mut out, Compression::new(3));
                data.serialize(&mut serde_json::Serializer::with_formatter(
                    &mut stream,
                    wire::Ascii(false),
                ))?;
                stream.finish()?;
            } else {
                data.serialize(&mut serde_json::Serializer::with_formatter(
                    &mut out,
                    wire::Ascii(false),
                ))?;
            }
            Ok(out.flush()?)
        }))
    }

    /// Build STAGE/mode exclusively. An overlap response publishes nothing.
    pub fn merge(stage: &Path, mode: &str, mac: Option<&Path>) -> Result<Value> {
        private(super::merge::build(stage, mode, mac))
    }

    /// argv includes the program name. Export defaults to the sandbox's synthetic
    /// .codex home. Merge accepts STAGE PEER or STAGE all LOCAL_DB.
    pub fn run(args: Vec<OsString>) -> Result<i32> {
        let mut args = args.into_iter().skip(1);
        match args.next().as_deref().and_then(|v| v.to_str()) {
            Some("export") => {
                let (mut identities, mut gzip, mut path) = (false, false, None);
                while let Some(arg) = args.next() {
                    match arg.to_str() {
                        Some("--identities") if !identities => identities = true,
                        Some("--gzip") if !gzip => gzip = true,
                        Some("--database") if path.is_none() => {
                            path = Some(args.next().context("expected database")?.into())
                        }
                        _ => anyhow::bail!("invalid fleet export arguments"),
                    }
                }
                let database = match path {
                    Some(path) => path,
                    None => private(sandbox::Sandbox::get())?.default_db(),
                };
                write_export(&database, identities, gzip, io::stdout().lock())?;
            }
            Some("merge") => {
                let stage = args.next().context("expected stage")?;
                let mode = args.next().context("expected mode")?;
                let mac = args.next();
                ensure!(args.next().is_none(), "invalid fleet merge arguments");
                let value = merge(
                    Path::new(&stage),
                    mode.to_str().context("invalid mode")?,
                    mac.as_deref().map(Path::new),
                )?;
                writeln!(io::stdout().lock(), "{value}")?;
            }
            _ => anyhow::bail!("expected fleet export or merge"),
        }
        Ok(0)
    }
}
#[cfg(any(target_os = "macos", target_os = "linux"))]
const LEDGER: &str = ".codex-usage/usage-ledger.sqlite3";
