"""Offline checks for both hosted packages, without Cargo or a developer cache."""
from dataclasses import replace
from hashlib import sha256
from io import BytesIO
import re
import subprocess
import sys
import tarfile
import tomllib

import pytest

from release_tooling_support import load_tool


notices = load_tool("native_notices")


def test_checked_in_notice_covers_every_locked_registry_version():
    lock = notices.LOCK.read_bytes()
    raw = notices.NOTICES.read_bytes().replace(b"\r\n", b"\n")
    notices.verify(notices.inventory(lock), raw)
    notices.verify(notices.inventory(lock), raw.replace(b"\n", b"\r\n"))
    packages = tomllib.loads(lock.decode())["package"]
    expected = {(p["name"], p["version"]) for p in packages if "source" in p}
    head, *parts = re.split(r"^----- (\[\d+\]) -----\n", raw.decode(), flags=re.MULTILINE)
    sections = dict(zip(parts[::2], parts[1::2], strict=True))
    seen = {}
    referenced = set()
    for line in head.split("Notice references\n")[1].strip().splitlines():
        package, declared, selected, refs = line.split(" | ")
        name, version = package.split()
        assert declared and selected and refs
        assert (name, version) not in seen
        seen[name, version] = "\n".join(sections[ref] for ref in refs.split())
        referenced.update(refs.split())
    assert seen.keys() == expected
    assert referenced == sections.keys()

    def text(name):
        return "\n".join(v for (n, _), v in seen.items() if n == name)

    assert "The author disclaims copyright" in text("libsqlite3-sys")
    assert "The rusqlite developers" in text("libsqlite3-sys")
    assert "UNICODE LICENSE V3" in text("unicode-ident")
    assert "Permission is hereby granted" in text("unicode-ident")
    assert "UNICODE, INC. LICENSE AGREEMENT" in text("regex-syntax")
    assert "tz code and data" in text("chrono-tz")
    assert "Microsoft Corporation" in text("windows-sys")
    assert "END OF TERMS AND CONDITIONS" in text("objc2-core-services")
    assert "Red Hat, Inc." in text("r-efi") and "@" not in text("r-efi")


def test_cli_works_outside_checkout_without_cargo(tmp_path):
    result = subprocess.run(
        [sys.executable, "-ISB", notices.__file__, "--check"], cwd=tmp_path,
        capture_output=True, text=True, check=True,
    )
    assert "Verified" in result.stdout


def test_lock_and_content_drift_are_independent_failures():
    raw = notices.NOTICES.read_bytes()
    crates = notices.inventory(notices.LOCK.read_bytes())
    for changed in (crates[:-1], [replace(crates[0], checksum="0" * 64), *crates[1:]]):
        with pytest.raises(ValueError, match="Cargo.lock"):
            notices.verify(changed, raw)
    with pytest.raises(ValueError, match="package inventory"):
        notices.verify(crates, raw.replace(b"windows-sys ", b"missing "))
    with pytest.raises(ValueError, match="reviewed SHA-256"):
        notices.verify(crates, raw.replace(b"UNICODE LICENSE V3", b"edited"))


@pytest.mark.parametrize("source", ['source = "git+https://example.invalid/"', "", 'source = "registry+other"'])
def test_non_registry_dependencies_are_not_silently_excluded(source):
    lock = f'version = 4\n[[package]]\nname = "outside"\nversion = "1.0.0"\n{source}\n'
    with pytest.raises(ValueError, match="Unexpected"):
        notices.inventory(lock.encode())


def fixture_crate(directory, name="fixture", version="1.0.0", license_id="MIT", **files):
    key = f"{name}-{version}"
    path = directory / f"{key}.crate"
    manifest = f'[package]\nname = "{name}"\nversion = "{version}"\nlicense = "{license_id}"'
    with tarfile.open(path, "w:gz") as archive:
        for filename, text in {"Cargo.toml": manifest, **files}.items():
            data = text.encode()
            member = tarfile.TarInfo(f"{key}/{filename}")
            member.size = len(data)
            archive.addfile(member, BytesIO(data))
    return notices.Crate(name, version, sha256(path.read_bytes()).hexdigest())


def test_only_license_material_is_collected_and_exact_duplicates_share_one_text(tmp_path):
    grant = "Permission is hereby granted to the synthetic fixture."
    files = {
        "README.md": "NOT_FOR_DISTRIBUTION",
        "src/lib.rs": "// Copyright Fixture\n// NOT_FOR_DISTRIBUTION\nfn main() {}",
        "NOTICE": "Additional fixture notice",
    }
    first = fixture_crate(tmp_path, LICENCE=grant, **files)
    second = fixture_crate(tmp_path, version="2.0.0", **{"license-mit": grant + "\r\n"})
    result = notices.generate([first, second], [tmp_path])
    assert result == notices.generate([first, second], [tmp_path])
    assert result.count(grant.encode()) == 1
    assert b"fixture 1.0.0" in result and b"fixture 2.0.0" in result
    assert b"Copyright Fixture" in result and b"Additional fixture notice" in result
    assert b"NOT_FOR_DISTRIBUTION" not in result and b"fn main" not in result


def test_archive_is_verified_before_reading_metadata(tmp_path):
    crate = fixture_crate(tmp_path, LICENSE="Permission is hereby granted")
    with pytest.raises(ValueError, match="Missing locked archive"):
        notices.generate([crate], [])
    (tmp_path / f"{crate.key}.crate").write_bytes(b"not a tarball")
    with pytest.raises(ValueError, match="Archive checksum mismatch"):
        notices.generate([crate], [tmp_path])


@pytest.mark.parametrize(("license_id", "failure"), [
    ("MIT", "Missing MIT grant"),
    ("Unreviewed", "Unreviewed license"),
    ("(MIT OR Apache-2.0) AND Unicode-3.0", "LICENSE-UNICODE"),
])
def test_missing_and_unreviewed_terms_fail_closed(tmp_path, license_id, failure):
    text = "missing" if license_id == "MIT" else "Permission is hereby granted"
    crate = fixture_crate(tmp_path, license_id=license_id, LICENSE=text)
    with pytest.raises(ValueError, match=failure):
        notices.generate([crate], [tmp_path])
