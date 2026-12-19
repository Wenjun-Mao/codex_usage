//! Single-frame Codex-style fixtures shared with the real collector test.
use ruzstd::encoding::{CompressionLevel, compress_to_vec};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub fn archive(path: &Path) -> PathBuf {
    let raw = fs::read(path).unwrap();
    let name = path.with_extension("jsonl.zst");
    let mut bytes = compress_to_vec(raw.as_slice(), CompressionLevel::Fastest);
    // The streaming encoder omits the pledged length. Supply the four-byte
    // content size used by a regular sized frame, retaining its checksum.
    assert_eq!(bytes[4], 4);
    bytes[4] |= 0x80;
    bytes.splice(6..6, u32::try_from(raw.len()).unwrap().to_le_bytes());
    fs::write(&name, bytes).unwrap();
    fs::remove_file(path).unwrap();
    name
}
