"""Small in-memory inputs for the real archive and build-cache readers."""
from hashlib import sha256
from io import BytesIO
import os
from pathlib import Path
import tarfile
from tempfile import TemporaryDirectory
from zipfile import ZipFile, ZipInfo

from release import archives, runtime_archive
from runtime_sources import Source, prepare
from runtime_windows_sources import prepare_python


def members(request):
    root = tarfile.TarInfo("install")
    root.type, root.mode = tarfile.DIRTYPE, 0o755
    records = [root]
    for name, mode, kind, target in request["rows"]:
        item = tarfile.TarInfo(name)
        item.type = {"file": tarfile.REGTYPE, "link": tarfile.SYMTYPE, "hard": tarfile.LNKTYPE}[kind]
        item.mode, item.linkname = mode, target
        records.append(item)
    return sorted(str(p) for p in runtime_archive.members_by_path(records))


def runtime(work, request):
    source = work / "bin"
    source.mkdir(mode=0o700)
    (source / "tool").write_bytes(b"fixture")
    if os.name != "nt":
        (source / "tool").chmod(0o700)
        (source / "alias").symlink_to("tool")
    archive = work / "bundle.tar.gz"
    runtime_archive.pack(source, archive, "inputs", "producer")
    install = runtime_archive.unpack(archive.read_bytes(), work / "staging",
        request.get("inputs", "inputs"), request.get("producer", "producer"))
    return [runtime_archive.tree(path) for path in (source, install)]


def bundle(request):
    if request["type"] == "tar":
        return members(request)
    with TemporaryDirectory() as temp:
        work = Path(temp)
        if request["type"] == "runtime":
            return runtime(work, request)
        buf = BytesIO()
        with ZipFile(buf, "w") as archive:
            for name, mode in request["rows"]:
                item = ZipInfo(name)
                # Write identical input bytes even when ZipInfo normalizes Windows separators.
                item.filename = name
                item.external_attr = mode << 16
                archive.writestr(item, b"original")
        if request["type"] == "zip":
            return sorted(archives.zip_files(buf.getvalue()))
        unpack = {"windows": prepare_python, "upstream": lambda root, src: prepare(src, root)}[request["type"]]
        path = work / "downloads" / "test.zip"
        path.parent.mkdir()
        path.write_bytes(buf.getvalue())
        src = Source("https://example.invalid/test.zip", "sha256", sha256(buf.getvalue()).hexdigest(), "tools")
        first = unpack(work, src)
        (first / "module").write_text("tainted")
        if request.get("corrupt"):
            path.write_bytes(b"changed")
        second = unpack(work, src)
        return {"same": first == second, "fresh": (second / "module").read_text(),
                "first": (first / "module").read_text()}
