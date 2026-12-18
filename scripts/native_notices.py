"""Check the VSIX's native notices offline: python scripts/native_notices.py --check

To refresh, pass --write --crate-dir DIR (repeat for multiple directories).
DIR contains original name-version.crate archives, not extracted sources.
Review the generated changes before updating REVIEWED_SHA256. Use --check
with the same directories for an independent byte-for-byte regeneration.
"""

import argparse
from dataclasses import dataclass
from hashlib import sha256
from io import BytesIO
from pathlib import Path
import re
import tarfile
import tomllib


ROOT = Path(__file__).resolve().parents[1]
LOCK = ROOT / "native/Cargo.lock"
NOTICES = ROOT / "extensions/vscode/THIRD_PARTY_NOTICES.txt"
REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"
REVIEWED_SHA256 = "06647414e16c0b32e6efedb65a4edcbf2d1d5962499690c2ded4041f401c58eb"
TITLE = """Codex Usage - native collector third-party notices

This inventory covers the complete crates.io dependency set in native/Cargo.lock,
including build, test and platform-specific dependencies. Not every package
is linked into every executable. Identical notice texts are shared below.
Package sources: https://crates.io/crates/<name>/<version>
"""


@dataclass(frozen=True, order=True)
class Crate:
    name: str
    version: str
    checksum: str

    @property
    def key(self):
        return f"{self.name}-{self.version}"


def inventory(lock):
    data = tomllib.loads(lock.decode("utf-8"))
    if data.get("version") != 4:
        raise ValueError("Unreviewed Cargo.lock format")
    crates = []
    for entry in data["package"]:
        name, version = entry["name"], entry["version"]
        if "source" not in entry:
            if "checksum" in entry or not (name == "codex-usage-native" or name.startswith("usage-")):
                raise ValueError(f"Unexpected local dependency: {name}")
            continue
        checksum = entry.get("checksum", "")
        if (entry["source"] != REGISTRY or not re.fullmatch(r"[a-zA-Z0-9_-]+", name)
                or not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+[-+a-zA-Z0-9.]*", version)
                or not re.fullmatch(r"[a-f0-9]{64}", checksum)):
            raise ValueError(f"Unexpected dependency source or checksum: {name}")
        crates.append(Crate(name, version, checksum))
    if not crates or len({c.key for c in crates}) != len(crates):
        raise ValueError("Empty or duplicate dependency inventory")
    return sorted(crates)


def preamble(crates):
    # Ignore lock order, local workspace versions and checkout line endings.
    entries = "".join(f"{c.name} {c.version} {c.checksum}\n" for c in crates)
    return (f"{TITLE}\nRegistry inventory ({len(crates)} packages) SHA-256: "
            f"{sha256(entries.encode()).hexdigest()}\n\n"
            "Package version | Declared license | Selected license | Notice references\n")


def archive(crate, directories):
    filename = crate.key + ".crate"
    for directory in directories:
        path = directory / filename
        if path.is_file():
            raw = path.read_bytes()
            if sha256(raw).hexdigest() != crate.checksum:
                raise ValueError(f"Archive checksum mismatch: {filename}")
            return tarfile.open(fileobj=BytesIO(raw), mode="r:gz")
    raise ValueError(f"Missing locked archive: {filename}")


def documents(crate, bundle):
    # Never unpack archives, follow links or collect arbitrary README/source text.
    files = {}
    for item in bundle:
        if not item.name.startswith(crate.key + "/"):
            raise ValueError(f"Unexpected archive root: {crate.key}")
        name = item.name[len(crate.key) + 1:]
        if name in files or not (item.isfile() or item.isdir()):
            raise ValueError(f"Duplicate or non-regular archive member: {crate.key}/{name}")
        files[name] = item

    def read(name):
        item = files.get(name)
        if not item or not item.isfile() or item.size > 1_000_000:
            raise ValueError(f"Missing or oversized license input: {crate.key}/{name}")
        return bundle.extractfile(item).read().decode("utf-8-sig").replace("\r\n", "\n")

    package = tomllib.loads(read("Cargo.toml"))["package"]
    if (package["name"], package["version"]) != (crate.name, crate.version):
        raise ValueError(f"Archive identity mismatch: {crate.key}")
    if not package.get("license") or package.get("license-file"):
        raise ValueError(f"Review license metadata for {crate.key}")
    return package["license"], files, read


def sqlite_notice(header):
    version = re.search(r'^#define SQLITE_VERSION\s+"([0-9.]+)"', header, re.MULTILINE)
    legal, boundary, _ = header.partition("\n**********")
    if not version or not boundary or "The author disclaims copyright" not in legal or len(legal) > 600:
        raise ValueError("Review SQLite header")
    lines = [line.removeprefix("**").strip() for line in legal.splitlines()[1:]]
    return f"SQLite {version[1]} (bundled by libsqlite3-sys)\n\n" + "\n".join(lines).strip()


def efi_notice(authors):
    # This crate places the MIT grant and copyright lines in AUTHORS, interleaved
    # with other license choices and a separate contributor contact directory.
    grant, sep, _ = authors.partition("AUTHORS-ASL:")
    copyright_lines, end, _ = authors.partition("COPYRIGHT:")[2].partition("\nAUTHORS:")
    grant = grant.partition("AUTHORS-MIT:")[2].strip()
    holders = [line.strip() for line in copyright_lines.splitlines() if line.strip().startswith("Copyright ")]
    if not sep or not end or not holders or not grant.startswith("Permission is hereby granted"):
        raise ValueError("Review r-efi AUTHORS license sections")
    return "\n".join(holders) + "\n\n" + "\n".join(line.strip() for line in grant.splitlines())


# These crates declare an Apache alternative but omit the full text. Supply
# the standard Apache 2.0 license from the locked winapi distribution.
APACHE_FALLBACK = {
    "objc2-core-foundation": "Zlib OR Apache-2.0 OR MIT",
    "objc2-core-services": "Zlib OR Apache-2.0 OR MIT",
    "winapi-i686-pc-windows-gnu": "MIT/Apache-2.0",
    "winapi-x86_64-pc-windows-gnu": "MIT/Apache-2.0",
}
MIT_CHOICES = {
    "MIT", "MIT OR Apache-2.0", "Apache-2.0 OR MIT", "MIT/Apache-2.0",
    "Unlicense/MIT", "Unlicense OR MIT", "0BSD OR MIT OR Apache-2.0",
    "MIT OR Zlib OR Apache-2.0", "Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT",
}
MIT_FILES = ("LICENSE-MIT", "license-mit", "LICENSE-MIT.md", "LICENSE", "LICENCE", "LICENSE.md", "LICENSE.txt")
OTHER_CHOICES = {
    "Unicode-3.0": ("Unicode-3.0", "LICENSE"),
    "Zlib": ("Zlib", "LICENSE"),
    "ISC": ("ISC", "LICENSE"),
    "BSD-3-Clause": ("BSD-3-Clause", "LICENSE"),
    "CC0-1.0": ("CC0-1.0", "LICENSE-CC0"),
    "CC0-1.0 OR MIT-0 OR Apache-2.0": ("CC0-1.0", "LICENSE"),
    "Apache-2.0 OR BSL-1.0": ("BSL-1.0", "LICENSE-BOOST"),
}


def terms(name, declared, files, read, apache):
    if name in APACHE_FALLBACK and declared == APACHE_FALLBACK[name]:
        return "Apache-2.0", [apache]
    if name == "r-efi" and declared == "MIT OR Apache-2.0 OR LGPL-2.1-or-later":
        return "MIT", [efi_notice(read("AUTHORS"))]
    if declared in OTHER_CHOICES:
        license_id, document = OTHER_CHOICES[declared]
        return license_id, [read(document)]
    unicode_data = declared == "(MIT OR Apache-2.0) AND Unicode-3.0"
    if declared not in MIT_CHOICES and not unicode_data:
        raise ValueError(f"Unreviewed license for {name}: {declared}")
    text = next((read(f) for f in MIT_FILES if f in files), "")
    if "permission is hereby granted" not in text.lower():
        raise ValueError(f"Missing MIT grant for {name}")
    if unicode_data:
        return "MIT AND Unicode-3.0", [text, read("LICENSE-UNICODE")]
    return "MIT", [text]


def supplementary(name, files, read):
    for path in ("COPYRIGHT", "COPYING", "NOTICE", "NOTICE.txt"):
        if path in files:
            yield read(path)
    if name == "chrono-tz":
        yield read("tz/LICENSE")
    elif name == "regex-syntax":
        yield read("src/unicode_tables/LICENSE-UNICODE")
    elif name == "libsqlite3-sys":
        yield sqlite_notice(read("sqlite3/sqlite3.h"))

    # Some MIT grants omit the copyright line, which is in the crate header.
    # Limit output to copyright lines and known continuations, not crate docs.
    if "src/lib.rs" in files:
        lines = read("src/lib.rs").splitlines()[:8]
        if lines and lines[0].startswith("// Copyright "):
            paragraph = []
            for line in lines:
                if not line.startswith("// "):
                    break
                if not line.startswith(("// Copyright ", "// file at the top-level ", "// http://rust-lang.org/COPYRIGHT")):
                    if name != "clap_derive" or len(paragraph) >= 3:
                        break
                paragraph.append(line[3:])
            yield "\n".join(paragraph)


def apache_text(crates, directories):
    if not any(c.name in APACHE_FALLBACK for c in crates):
        return None
    provider = next((c for c in crates if c.name == "winapi"), None)
    if not provider:
        raise ValueError("Missing locked Apache license provider")
    with archive(provider, directories) as bundle:
        _, _, read = documents(provider, bundle)
        text = read("LICENSE-APACHE")
        if "Version 2.0, January 2004" not in text or "END OF TERMS AND CONDITIONS" not in text:
            raise ValueError("Review Apache license provider")
        return text


def generate(crates, directories):
    apache = apache_text(crates, directories)
    sections = {}
    rows = []
    for crate in crates:
        with archive(crate, directories) as bundle:
            declared, files, read = documents(crate, bundle)
            selected, texts = terms(crate.name, declared, files, read, apache)
            texts.extend(supplementary(crate.name, files, read))
        references = []
        for text in texts:
            normalized = "\n".join(line.rstrip() for line in text.splitlines()).strip("\n")
            if not normalized:
                raise ValueError(f"Empty notice for {crate.key}")
            ref = sections.setdefault(normalized, f"[{len(sections) + 1:03d}]")
            references.append(ref)
        rows.append(f"{crate.name} {crate.version} | {declared} | {selected} | {' '.join(references)}")
    body = "\n\n".join(f"----- {ref} -----\n\n{text}" for text, ref in sections.items())
    return (preamble(crates) + "\n".join(rows) + "\n\n" + body + "\n").encode("utf-8")


def verify(crates, raw, directories=()):
    data = raw.replace(b"\r\n", b"\n")
    prefix = preamble(crates).encode()
    if not data.startswith(prefix):
        raise ValueError("Third-party notices do not match native/Cargo.lock")
    rows = data[len(prefix):].split(b"\n\n", 1)[0].decode().splitlines()
    if [row.partition(" | ")[0] for row in rows] != [f"{c.name} {c.version}" for c in crates]:
        raise ValueError("Third-party package inventory mismatch")
    if sha256(data).hexdigest() != REVIEWED_SHA256:
        raise ValueError("Third-party notice text differs from the reviewed SHA-256")
    if directories and data != generate(crates, directories):
        raise ValueError("Third-party notices differ from locked archive regeneration")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true", help="Verify the checked-in inventory and notice text")
    mode.add_argument("--write", action="store_true", help="Regenerate notices from locked .crate archives")
    parser.add_argument("--crate-dir", action="append", type=Path, default=[], help="Archive directory (repeatable)")
    args = parser.parse_args()
    if args.write and not args.crate_dir:
        parser.error("--write requires --crate-dir")
    try:
        crates = inventory(LOCK.read_bytes())
        if args.write:
            data = generate(crates, args.crate_dir)
            NOTICES.write_bytes(data)
            print(f"Generated {len(crates)} package notices; review SHA-256 {sha256(data).hexdigest()}")
        else:
            verify(crates, NOTICES.read_bytes(), args.crate_dir)
            print(f"Verified {len(crates)} locked packages and third-party notices")
    except (OSError, ValueError, KeyError, tarfile.TarError) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
