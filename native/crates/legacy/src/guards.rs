use crate::paths::{self, Identity};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

pub struct Guard {
    pub offset: i64,
    pub head: String,
    pub boundary: String,
}

impl Guard {
    fn matches(&self, file: &mut File) -> Result<bool> {
        let offset = u64::try_from(self.offset)?;
        if offset > file.metadata()?.len() {
            return Ok(false);
        }
        let size = offset.min(64 * 1024);
        let mut buf = vec![0; size as usize];
        let mut hash = |start| -> Result<String> {
            file.seek(SeekFrom::Start(start))?;
            file.read_exact(&mut buf)?;
            Ok(hex::encode(Sha256::digest(&buf)))
        };
        let head = hash(0)?;
        Ok(head == self.head
            && if offset == size {
                head == self.boundary
            } else {
                hash(offset - size)? == self.boundary
            })
    }
}

pub struct Pin {
    path: PathBuf,
    id: Identity,
    pub guard: Guard,
}

impl Pin {
    pub fn load(
        root: &Path,
        db: &Connection,
        key: &str,
        prior: Option<&Guard>,
    ) -> Result<Option<(Self, bool)>> {
        let (raw,dir,missing,error,size):(String,String,bool,String,i64)=db.prepare_cached(
            "select path,session_dir,is_missing,coalesce(error,''),size_bytes from files where file_key=?")?
            .query_row([key],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?)))?;
        let path = PathBuf::from(&raw);
        paths::inspect(root, &path, false)?;
        paths::inspect(root, Path::new(&dir), true)?;
        ensure!(
            path.starts_with(&dir) && path.extension().is_some_and(|s| s == "jsonl"),
            "invalid legacy session path"
        );
        ensure!(!db.prepare_cached("select 1 from usage_records where file_key=?1 and file_path!=?2
            union all select 1 from session_metadata where file_key=?1 and (file_path!=?2 or session_dir!=?3)")?
            .exists((key,&raw,&dir))?,"inconsistent legacy file paths");
        if missing || !error.is_empty() {
            return Ok(None);
        }
        let row = db
            .prepare_cached(
                "select byte_offset,head_sha256,boundary_sha256,source_device,source_inode,
             json_valid(state_json) and next_record_index>=0 and next_candidate_index>=0
             from parser_checkpoints where file_key=?",
            )?
            .query_row([key], |r| {
                Ok((
                    Guard {
                        offset: r.get(0)?,
                        head: r.get(1)?,
                        boundary: r.get(2)?,
                    },
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, bool>(5)?,
                ))
            })
            .optional()?;
        let Some((guard, device, inode, valid)) = row else {
            return Ok(None);
        };
        ensure!(valid && guard.offset <= size, "invalid parser checkpoint");
        let (mut file, id) = paths::read(root, &path)
            .context("source unavailable during ledger guard validation")?;
        let zero = |s: &str| {
            if s.is_empty() {
                Ok(0)
            } else {
                s.parse::<u64>()
            }
        };
        let (device, inode) = (zero(&device)?, zero(&inode)?);
        ensure!(
            (device == 0 || id.device == device)
                && (inode == 0 || id.inode == inode)
                && guard.matches(&mut file)?,
            "source changed after its parser checkpoint"
        );
        let retains = match prior {
            Some(p) => p.matches(&mut file)?,
            None => false,
        };
        Ok(Some((Self { path, id, guard }, retains)))
    }

    pub fn verify(&self, root: &Path) -> Result<()> {
        let (mut file, id) = paths::read(root, &self.path)?;
        ensure!(
            self.id == id && self.guard.matches(&mut file)?,
            "source changed during ledger guard validation"
        );
        Ok(())
    }
}
