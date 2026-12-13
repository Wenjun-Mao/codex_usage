"""Transport only the installed dependency runtime, preserving its exact tree."""
from hashlib import file_digest
from io import BytesIO
import json
from pathlib import PurePosixPath
import stat
import tarfile

from .policy import canonical, require

MANIFEST = "runtime.json"
MAX_ENTRIES = 20000
MAX_TREE = 1024**3
MAX_MANIFEST = 8 * 1024**2


def safe_path(name):
    path = PurePosixPath(name)
    require(path.parts and not path.is_absolute() and ".." not in path.parts
        and not any(c in name for c in "\\:\0\n\r") and path.as_posix() == name,
        "Unsafe runtime archive path")
    return path


def tree(root):
    inventory = {".": {"kind": "directory", "mode": stat.S_IMODE(root.lstat().st_mode)}}
    for path in sorted(root.rglob("*")):
        relative = path.relative_to(root).as_posix()
        mode = path.lstat().st_mode
        record = {"mode": stat.S_IMODE(mode)}
        if stat.S_ISLNK(mode):
            record.update(kind="link", target=path.readlink().as_posix())
        elif stat.S_ISDIR(mode):
            record.update(kind="directory")
        elif stat.S_ISREG(mode):
            with path.open("rb") as stream:
                record.update(kind="file", sha256=file_digest(stream, "sha256").hexdigest(),
                    bytes=stream.tell())
        else:
            raise ValueError("Foreign object in runtime tree")
        inventory[relative] = record
    return inventory


def members_by_path(archive):
    members = {}
    folded = set()
    size = 0
    for member in archive:
        path = safe_path(member.name)
        require(member.name.casefold() not in folded, "Duplicate runtime member")
        folded.add(member.name.casefold())
        require(member.type in (tarfile.REGTYPE, tarfile.DIRTYPE, tarfile.SYMTYPE)
            and not member.issparse() and 0 <= member.mode <= 0o777,
            "Foreign runtime archive object or mode")
        require(member.issym() or not member.mode & 0o022, "Writable shared runtime member")
        require(member.size >= 0 and (member.isfile() or member.size == 0), "Invalid runtime member size")
        size += member.size
        require(len(folded) <= MAX_ENTRIES and size <= MAX_TREE, "Runtime tree exceeds bounds")
        members[path] = member
    for path, member in members.items():
        if path == PurePosixPath(MANIFEST):
            require(member.isfile() and 0 < member.size <= MAX_MANIFEST, "Invalid runtime manifest")
            continue
        require(path.parts[0] == "install" and (path.parent == PurePosixPath(".")
            or (path.parent in members and members[path.parent].isdir())), "Unsafe runtime archive tree")
        if member.issym():
            target = path.parent / safe_path(member.linkname)
            require(target in members and members[target].isfile(), "Unsafe runtime link target")
    require(members.get(PurePosixPath("install")) is not None
        and members[PurePosixPath("install")].isdir(), "Missing install tree")
    return members


def pack(install, destination, inputs, producer):
    inventory = tree(install)
    manifest = canonical({"schema": 1, "inputs": inputs, "producer": producer, "tree": inventory})
    with tarfile.open(destination, "x:gz", compresslevel=3, dereference=True) as archive:
        member = tarfile.TarInfo(MANIFEST)
        member.size = len(manifest)
        member.mode = 0o644
        archive.addfile(member, BytesIO(manifest))
        archive.add(install, arcname="install", recursive=False)
        for name, record in inventory.items():
            if name == ".":
                continue
            source = install / name
            if record["kind"] == "link":
                member = tarfile.TarInfo(f"install/{name}")
                member.type = tarfile.SYMTYPE
                member.linkname = record["target"]
                member.mode = record["mode"]
                archive.addfile(member)
            else:
                archive.add(source, arcname=f"install/{name}", recursive=False)


def unpack(bundle, staging, inputs, producer):
    """The caller verifies the external digest before supplying bundle bytes."""
    with tarfile.open(fileobj=BytesIO(bundle), mode="r:gz") as archive:
        members = members_by_path(archive)
        require(PurePosixPath(MANIFEST) in members, "Missing runtime manifest")
        with archive.extractfile(members.pop(PurePosixPath(MANIFEST))) as stream:
            manifest = json.load(stream)
        require(type(manifest) is dict and type(manifest.get("schema")) is int and manifest["schema"] == 1
            and manifest.get("inputs") == inputs and manifest.get("producer") == producer,
            "Runtime inputs or producer changed")
        # Validation forbids symlink parents, specials and escaping targets.
        archive.extractall(staging, members=members.values(),
            filter=lambda member, _: member.replace(uid=None, gid=None, uname=None, gname=None))
    install = staging / "install"
    require(tree(install) == manifest.get("tree"), "Runtime file, mode or link inventory differs")
    return install
