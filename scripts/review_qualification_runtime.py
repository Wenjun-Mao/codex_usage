"""Read-only review of two independently supplied qualification runtime pins.

Never runs a downloaded binary, sets a variable or requests an Actions run.
"""
import argparse
from dataclasses import asdict
from hashlib import file_digest
from io import BytesIO
import json
from pathlib import PurePosixPath
import subprocess
import tarfile
from time import monotonic
from zipfile import BadZipFile

import qualification_runtime as runtime
from release.github import GitHub
from release.policy import ROOT, REPOSITORY, canonical, contract_blobs, digest, fingerprint, positive, require
from release.process_runs import fresh_run
from release.process_timings import workflow_timing
from release.runtime_archive import MANIFEST, members_by_path


def _run(api, producer):
    run = fresh_run(api, producer["run"])
    require(run.get("id") == producer["run"] and run.get("run_attempt") == producer["attempt"]
        and run.get("head_sha") == producer["source"] and run.get("head_branch") == "main"
        and run.get("path") == runtime.PRODUCER and run.get("event") == "workflow_dispatch"
        and run.get("repository", {}).get("full_name") == REPOSITORY
        and run.get("head_repository", {}).get("id") == positive(run["repository"]["id"])
        and run.get("status") == "completed" and run.get("conclusion") == "success",
        "Select the latest successful, exact main producer attempt")
    return run


def _inventory(archive, members):
    # Check original modes in the archive. Recreating a Linux symlink on a Mac
    # can change its mode even when the archived bytes are exactly right.
    inventory = {}
    for path, member in members.items():
        name = path.relative_to("install").as_posix()
        entry = {"mode": member.mode}
        if member.issym():
            entry.update(kind="link", target=member.linkname)
        elif member.isdir():
            entry.update(kind="directory")
        else:
            with archive.extractfile(member) as data:
                entry.update(kind="file", bytes=member.size, sha256=file_digest(data, "sha256").hexdigest())
        inventory[name] = entry
    return inventory


def _bundle_inputs(bundle, target, expected, producer):
    with tarfile.open(fileobj=BytesIO(bundle), mode="r:gz") as archive:
        members = members_by_path(archive)
        with archive.extractfile(members.pop(PurePosixPath(MANIFEST))) as handle:
            manifest = json.load(handle)
        require(type(manifest["schema"]) is int and manifest["schema"] == 1
            and canonical(manifest["producer"]) == canonical(producer), "Foreign runtime manifest")
        inputs = manifest["inputs"]
        require(canonical(_inventory(archive, members)) == canonical(manifest["tree"]),
            "Runtime file, mode or link inventory differs")
    require(fingerprint(inputs) == expected and inputs["target"] == target
        and inputs["platform"] == list(runtime.TARGETS[target])
        and inputs["sources"] == [asdict(s) for s in (runtime.SQLITE, runtime.PYTHON, runtime.OPENSSL)]
        and inputs["builder"] == {name: runtime.file_sha(ROOT / name) for name in runtime.INPUT_FILES},
        "Producer inputs differ from the reviewed build")
    image = inputs["image"]
    require(all(type(image.get(k)) is str and image[k] for k in ("RUNNER_OS", "RUNNER_ARCH", "ImageOS", "ImageVersion")),
        "Missing producer runner identity")
    return inputs


def _review_one(api, run, producer, target, pin):
    identifier = positive(pin.split(":", 1)[0])
    record = api.json(f"{api.prefix}/actions/artifacts/{identifier}")
    prefix = runtime.artifact_name(target, producer, "")
    require(record["workflow_run"]["id"] == run["id"] and record["name"].startswith(prefix),
        "Pin does not belong to the selected producer, attempt and target")
    identity = digest(record["name"][len(prefix):])
    bundle, origin, artifact = runtime.download(api, target, pin, run["repository"]["id"], identity)
    require(origin == producer, "Runtime producer changed during review")
    inputs = _bundle_inputs(bundle, target, identity, producer)
    return {**artifact, "input_sha256": identity, "image": inputs["image"],
        "expires_at": record.get("expires_at"), "transport_bytes": record["size_in_bytes"]}


def review(api, run_id, attempt, source, pins):
    started = monotonic()
    producer = runtime.producer_record(run_id, attempt, source)
    require(set(pins) == set(runtime.TARGETS), "Review exactly two runtime targets")
    run = _run(api, producer)
    actual = api.contract_tree(source)
    local = contract_blobs()
    require(all(actual.get(path) == local[path] for path in runtime.INPUT_FILES),
        "Producer source differs from local builder inputs")
    jobs = api.jobs(producer["run"], producer["attempt"])
    require(len(jobs) == len(pins) and {j["name"] for j in jobs} == {f"Clean runtime ({t})" for t in pins}
        and all(j["run_id"] == run["id"] and j["run_attempt"] == run["run_attempt"]
            and j["head_sha"] == source and j["conclusion"] == "success" for j in jobs),
        "Both clean jobs must have succeeded on this attempt; no copied siblings")
    timing = workflow_timing(run, jobs)
    # Bound memory to a single downloaded runtime and inventory at a time.
    targets = {t: _review_one(api, run, producer, t, pins[t]) for t in runtime.TARGETS}
    require(_run(api, producer)["repository"]["id"] == run["repository"]["id"], "Producer changed")
    return {"schema": 1, "purpose": "runtime-review-only", "producer": producer, "targets": targets,
        "timing": timing, "review_seconds": round(monotonic() - started, 3)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--run", required=True, type=positive)
    parser.add_argument("--attempt", required=True, type=positive)
    parser.add_argument("--source", required=True, help="Independently reviewed producer commit SHA")
    for platform in ("linux", "macos"):
        parser.add_argument(f"--{platform}-pin", required=True, metavar="ARTIFACT_ID:SHA256")
    args = parser.parse_args()
    try:
        result = review(GitHub(), args.run, args.attempt, args.source,
            {"linux-core": args.linux_pin, "macos-package": args.macos_pin})
    except (KeyError, ValueError, TypeError, OSError, subprocess.SubprocessError, tarfile.TarError, BadZipFile) as error:
        parser.error(f"Runtime review failed ({type(error).__name__}); check attempt, source, pins and transport")
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
