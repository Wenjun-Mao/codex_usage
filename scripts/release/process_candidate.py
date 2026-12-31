"""Bind on-demand release work to the retained checkout and actual inputs."""
from hashlib import sha256
import json
import re

from .policy import ROOT, REPOSITORY, contract_files, contract_identity, package_version, require
from .process_state import command


def git(*args, root=ROOT, raw=False):
    return command(["git", *args], root=root, capture=True, timeout=90, strip=not (raw or "-z" in args))


def pending_inputs(root):
    # Standalone editor, web and offline research tools can coexist with the
    # release checkout. Their public entrypoints are in the trusted contract.
    optional = ("native/editor/", "native/packaging/", "native/qualification/", "native/web-adapter/")
    protected = ("src/", "scripts/", "tests/", ".github/", "extensions/vscode/", ".cargo/")
    gates = ("native/qualification/report/", "native/qualification/windows/desktop/",
             "native/qualification/suite/", "native/qualification/visual/")
    untracked = git("ls-files", "--others", "--exclude-standard", "-z", root=root).split("\0")
    bound = set(contract_files(root)) if any(path.startswith(optional) for path in untracked) else set()
    return [path for path in untracked if path in bound or path.startswith(protected)
            or (path.startswith(gates) and not path.endswith(".md"))
            or (path.startswith("native/") and not path.startswith(optional))]


def candidate(*, root=ROOT, allow_receipt_edits=False):
    require(git("branch", "--show-current", root=root) == "main", "Use retained main, not an implicit worktree")
    dirty = git("diff", "HEAD", "--name-only", "--", root=root).splitlines()
    allowed = {"docs/release.md", "docs/release/qualified-promotion.md"} if allow_receipt_edits else set()
    require(set(dirty) <= allowed, "Commit tracked candidate changes first")
    remote = git("remote", "get-url", "origin", root=root)
    require(remote in (f"https://github.com/{REPOSITORY}.git", f"git@github.com:{REPOSITORY}.git"),
        "Unexpected origin")
    require(not pending_inputs(root), "Stage/commit new executable, test or extension inputs first")
    return {"repository": REPOSITORY, "sha": git("rev-parse", "HEAD", root=root),
        "version": package_version(root), "contract": contract_identity(root)}


def unchanged(expected, *, root=ROOT):
    require(candidate(root=root) == expected, "Candidate changed while release work was running")


def inputs(root=ROOT):
    """Hash actual tracked worktree bytes, including staged additions/deletions."""
    require(not pending_inputs(root), "Stage new candidate code/tests before local preflight")
    names = git("ls-files", "-z", root=root).split("\0")
    result = {}
    for name in sorted(set(filter(None, names))):
        path = root / name
        require(not path.is_symlink(), f"Symlinked release input: {name}")
        result[name] = sha256(path.read_bytes()).hexdigest() if path.exists() else None
    return result


def changes(base, root=ROOT):
    require(re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", base) is not None, "Choose an explicit release base tag")
    sha = git("rev-parse", "--verify", f"refs/tags/{base}^{{commit}}", root=root)
    git("merge-base", "--is-ancestor", sha, "HEAD", root=root)
    # --no-renames includes both old and new paths, avoiding a rename selection hole.
    names = git("diff", "--no-renames", "--name-only", "-z", sha, "--", root=root).split("\0")
    return sha, sorted(set(filter(None, names)))


def assert_remote_main(api, expected):
    record = json.loads(api.raw(f"{api.prefix}/git/ref/heads/main"))
    require(record["object"]["sha"] == expected["sha"], "Push exact candidate to main before dispatch")
