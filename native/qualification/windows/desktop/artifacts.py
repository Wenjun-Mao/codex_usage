"""Admit fixed editor bytes and one independently identified Windows package."""

import hashlib
import json
import ntpath
from pathlib import Path, PurePosixPath
import re
import shutil
import stat
import urllib.request
from xml.etree import ElementTree
from zipfile import ZipFile

from evidence import COMMIT, HOST, TARGET, VERSION, require

AGENT = "bin/win32-x64/codex-usage-agent.exe"
EDITOR = "44a030a34bcb10438b797462c275f027caf9ed2a6803d481aa307a0e99eecc42"
ARCHIVE_BYTES = 366_088_429
PRIVATE_ID = "local-only.codex-usage-rust-local-only"
HERE = Path(__file__).resolve().parent


def ordinary(path, *, directory=False):
    info = path.lstat()
    require(not getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT
            and (stat.S_ISDIR(info.st_mode) if directory else
                 stat.S_ISREG(info.st_mode) and info.st_nlink == 1), "unexpected file type")
    return info


def digest(path):
    ordinary(path)
    with path.open("rb") as src:
        return hashlib.file_digest(src, "sha256").hexdigest()


class Direct(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args):
        raise ValueError("unexpected host redirect")


def download(destination):
    client = urllib.request.build_opener(urllib.request.ProxyHandler({}), Direct())
    with client.open(HOST["url"], timeout=90) as src, destination.open("xb") as out:
        require(src.status == 200 and src.url == HOST["url"], "unexpected host response")
        while chunk := src.read(1 << 20):
            require(out.tell() + len(chunk) <= ARCHIVE_BYTES, "excess host bytes")
            out.write(chunk)


def inventory(archive, maximum):
    rows = archive.infolist()
    require(0 < len(rows) <= 10_000 and sum(r.file_size for r in rows) <= maximum,
            "archive bounds")
    seen = set()
    for row in rows:
        name = row.filename.removesuffix("/")
        path = PurePosixPath(name)
        key = name.casefold()
        require(name and not path.is_absolute() and name == path.as_posix()
                and row.orig_filename == row.filename and key not in seen
                and ".." not in path.parts and "\\" not in name and ":" not in name
                and not ntpath.isreserved(name)
                and not stat.S_ISLNK(row.external_attr >> 16)
                and not row.external_attr & stat.FILE_ATTRIBUTE_REPARSE_POINT,
                "unsafe archive entry")
        seen.add(key)
    return [r.filename for r in rows if not r.is_dir()]


def unpack(archive, names, directory, prefix=""):
    directory.mkdir()
    for name in names:
        if name.startswith(prefix):
            target = directory / name.removeprefix(prefix)
            target.parent.mkdir(parents=True, exist_ok=True)
            with archive.open(name) as src, target.open("xb") as out:
                shutil.copyfileobj(src, out, 1 << 20)


def editor(package, directory):
    require(ordinary(package).st_size == ARCHIVE_BYTES and digest(package) == HOST["sha256"],
            "unapproved editor")
    with ZipFile(package) as archive:
        unpack(archive, inventory(archive, 1200 << 20), directory)
    app = directory / COMMIT[:10] / "resources/app"
    product = json.loads((app / "product.json").read_bytes())
    code = directory / "Code.exe"
    require(digest(code) == EDITOR and product["commit"] == COMMIT and "target" not in product
            and json.loads((app / "package.json").read_bytes())["version"] == VERSION,
            "portable editor identity")
    return code


def package_identity(archive, names, release):
    require({n for n in names if n.startswith("extension/bin/")} == {"extension/" + AGENT}
            and "extension/out/extension.js" in names, "collector or extension missing")
    meta = json.loads(archive.read("extension/package.json"))
    xml = ElementTree.fromstring(archive.read("extension.vsixmanifest"))
    identities = list(xml.iter("{http://schemas.microsoft.com/developer/vsx-schema/2011}Identity"))
    version = meta["version"]
    identifier = meta["publisher"] + "." + meta["name"]
    require(len(identities) == 1 and all(identities[0].get(k) == v for k, v in {
        "Publisher": meta["publisher"], "Id": meta["name"], "Version": version,
        "TargetPlatform": TARGET,
    }.items()) and meta["main"] == "./out/extension.js"
            and "onStartupFinished" in meta["activationEvents"], "VSIX manifest disagreement")
    if release is None:
        require(identifier == PRIVATE_ID and version == "0.0.0" and meta["private"] is True,
                "wrong rehearsal package")
    else:
        notices = "extension/THIRD_PARTY_NOTICES.txt"
        require(notices in names and archive.read(notices).strip(), "missing release notices")
        require(all(meta[key] == release[key] for key in ("publisher", "name", "version"))
                and meta["name"] == "codex-usage-dashboard" and version != "0.0.0"
                and re.fullmatch(r"\d+\.\d+\.\d+", version), "wrong release package")
    return identifier.lower(), version


def extension(package, target, *, pin, release):
    require(0 < ordinary(package).st_size <= 250 << 20, "package size")
    actual = digest(package)
    require(pin == actual, "unapproved VSIX")
    with ZipFile(package) as archive:
        names = inventory(archive, 250 << 20)
        identifier, version = package_identity(archive, names, release)
        files = {n.removeprefix("extension/"): hashlib.sha256(archive.read(n)).hexdigest()
                 for n in names if n.startswith("extension/")}
        unpack(archive, names, target, "extension/")
    verify(target, files)
    require(digest(package) == actual, "VSIX changed")
    return identifier, version, files


def verify(directory, files):
    # Do not follow links to verify a purportedly unchanged tree.
    ordinary(directory, directory=True)
    observed = {}
    for root, folders, names in directory.walk(on_error=_fail):
        for folder in folders:
            ordinary(root / folder, directory=True)
        for name in names:
            file = root / name
            observed[file.relative_to(directory).as_posix()] = digest(file)
    require(observed == files, "unpacked contents changed")


def _fail(error):
    raise error
