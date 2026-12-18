"""Source-bound Rust and SQLite identity for the executable shipped in each VSIX."""
from hashlib import sha256
from importlib.util import module_from_spec, spec_from_file_location
import json
from pathlib import Path
import re

from .policy import ROOT, canonical, require

RUST_VERSION = "1.98.0"
SQLITE_SOURCE = "2026-10-16 14:45:20 555e07ef33f69a0957d24d8e555b702464a131d6f1607f4c3c1e4551e8e6ca76"
TRIPLES = {"darwin-arm64": "aarch64-apple-darwin", "win32-x64": "x86_64-pc-windows-msvc"}
FORMATS = {"darwin-arm64": "Mach-O arm64 macOS", "win32-x64": "PE32+ x64 Windows"}
EVIDENCE = "native-runtime.json"
DESKTOP_PROOF = "windows-desktop.json"
WAL_PROOF = "sqlite-maintenance.json"


def lock_digest(root: Path = ROOT):
    return sha256((root / "native/Cargo.lock").read_bytes().replace(b"\r\n", b"\n")).hexdigest()


def validate_native_runtime(files, package):
    require(EVIDENCE in files, "Missing native runtime proof")
    proof = json.loads(files[EVIDENCE])
    target = package["target"]
    require(isinstance(proof, dict) and target in TRIPLES and proof.get("target") == target
            and proof.get("contract") == "native-runtime-v1"
            and proof.get("collector_sha256") == package["collector_sha256"]
            and proof.get("triple") == TRIPLES[target] and proof.get("format") == FORMATS[target]
            and proof.get("rustc") == RUST_VERSION and proof.get("cargo_lock_sha256") == lock_digest(),
            "Foreign native runtime proof")
    imports = proof.get("imports")
    require(isinstance(imports, list) and imports and all(isinstance(name, str) and name
            and not re.search(r"python|sqlite|vcruntime|msvcp\d", name, re.I) for name in imports),
            "Unexpected native runtime import")
    if target == "win32-x64":
        require("kernel32.dll" in imports and all(re.fullmatch(r"[a-z0-9_-]+\.dll", name)
                for name in imports), "Invalid Windows imports")
    else:
        require("/usr/lib/libSystem.B.dylib" in imports and all(name.startswith(("/usr/lib/",
                "/System/Library/Frameworks/")) and ".." not in name for name in imports),
                "Invalid macOS imports")
    info = proof.get("engine")
    require(isinstance(info, dict) and info.get("collector_version") == package["version"]
            and info.get("runtime") == "rust" and info.get("managed_rollout") is True
            and info.get("binding") == "rusqlite (bundled)" and info.get("version") == "3.54.1"
            and info.get("source_id") == SQLITE_SOURCE, "Wrong collector build or SQLite engine")
    options = info.get("compile_options")
    require(isinstance(options, list) and all(isinstance(s, str) and not s.startswith("OMIT_")
            for s in options) and sorted(set(options)) == options
            and {"ENABLE_DBSTAT_VTAB", "THREADSAFE=1"} <= set(options)
            and not any(s.startswith("THREADSAFE=") and s != "THREADSAFE=1" for s in options),
            "Incompatible native SQLite compile options")
    require(files[EVIDENCE] == canonical(proof), "Noncanonical native runtime proof")
    return proof


def validate_wal(files, runtime):
    require(WAL_PROOF in files, "Missing WAL recovery proof")
    record = json.loads(files[WAL_PROOF])
    expected = {**runtime["engine"], "managed_rollout": False}
    require(isinstance(record, dict) and record.get("contract") == "collector-wal-http-v1"
            and record.get("collector_sha256") == runtime["collector_sha256"]
            and canonical(record.get("runtime")) == canonical(expected)
            and record.get("synthetic_probe") is True and record.get("records_equal") is True
            and record.get("source_unchanged") is True and record.get("integrity") == "ok",
            "Unexpected WAL recovery proof")
    for stage in ("blocked", "restarted"):
        row = record.get(stage)
        require(isinstance(row, dict) and row.get("outcome") == "partial"
                and all(type(row.get(key)) is int for key in ("log_frames", "checkpointed_frames"))
                and row["log_frames"] > row["checkpointed_frames"] >= 0,
                "Missing blocked WAL evidence")
    row = record.get("completed")
    require(isinstance(row, dict) and row.get("outcome") == "reclaimed"
            and type(row.get("wal_before")) is int and row["wal_before"] > 0
            and type(row.get("wal_after")) is int and row["wal_after"] == 0,
            "WAL was not fully reclaimed")
    return record


def desktop_verifier():
    # Import the same pure validator on every OS, without adding the Windows
    # harness's executable helpers to the release process's import path.
    location = ROOT / "native/qualification/windows/desktop/evidence.py"
    spec = spec_from_file_location("windows_desktop_evidence", location)
    module = module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def validate_windows(files, source, package):
    require(DESKTOP_PROOF in files, "Missing Windows desktop proof")
    raw = files[DESKTOP_PROOF]
    record = json.loads(raw)
    require(raw == canonical(record), "Noncanonical Windows desktop proof")
    desktop_verifier().validate_hosted(record, source_sha=source["sha"], package_sha256=package["sha256"],
                                      version=source["version"], agent_sha256=package["collector_sha256"])
    return record
