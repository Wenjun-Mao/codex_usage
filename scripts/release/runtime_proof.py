"""Bind qualification runtime preparation evidence to the original gate."""
import json
import re

from .archives import file_identity
from .policy import canonical, digest, positive, require

PRODUCER_WORKFLOW = ".github/workflows/qualification-runtime.yml"
RUNTIME_EVIDENCE = "runtime-preparation.json"
RUNTIME_TARGETS = {"core": "linux-core", "package-darwin-arm64": "macos-package"}
FALLBACK_STAGES = {"runner-inputs", "producer-or-download",
    "archive-inputs-or-inventory", "restored-runtime-check"}


def native_packages(version):
    # Older receipts and timelines remain inspectable. Trust the version bound
    # to the checked-out source, never a flag chosen by a payload.
    return int(version.split(".", 1)[0]) >= 3


def runtime_targets(version):
    return {"core": "linux-core"} if native_packages(version) else RUNTIME_TARGETS


def clean_reason(reason):
    if not isinstance(reason, str):
        return False
    stage, _, error = reason.partition("/")
    return reason == "unconfigured" or (stage in FALLBACK_STAGES
        and re.fullmatch(r"[A-Za-z][A-Za-z0-9_]*", error) is not None)


def validate_evidence(gate, evidence, origin, files):
    require(isinstance(evidence, dict) and type(evidence.get("schema")) is int and evidence["schema"] == 1
        and evidence.get("target") == RUNTIME_TARGETS[gate], "Missing or foreign runtime preparation proof")
    common = {"schema", "target", "mode", "input_sha256", "seconds"}
    seconds = evidence.get("seconds")
    require(type(seconds) in (int, float) and 0 <= seconds < float("inf"), "Invalid runtime preparation time")
    if evidence.get("mode") == "restored":
        fields = {"producer", "artifact_id", "artifact_sha256"}
        require(set(evidence) == common | fields, "Incomplete restored runtime proof")
        for key in ("input_sha256", "artifact_sha256"):
            digest(evidence[key])
        producer = evidence["producer"]
        require(isinstance(producer, dict) and set(producer) == {"run", "attempt", "source", "workflow"}
            and producer["workflow"] == PRODUCER_WORKFLOW and type(producer["source"]) is str
            and re.fullmatch(r"[a-f0-9]{40}", producer["source"]) is not None,
            "Foreign runtime producer proof")
        require(all(type(value) is int for value in (producer["run"], producer["attempt"], evidence["artifact_id"]))
            and positive(producer["run"]) != origin["run"] and positive(producer["attempt"])
            and positive(evidence["artifact_id"]), "Invalid runtime producer/artifact identity")
    else:
        require(evidence.get("mode") == "built" and set(evidence) == common | {"reason"}
            and clean_reason(evidence["reason"]),
            "Incomplete clean runtime proof")
        if evidence["input_sha256"] is not None:
            digest(evidence["input_sha256"])
    require(files.get(RUNTIME_EVIDENCE) == file_identity(canonical(evidence)), "Runtime preparation evidence hash differs")
    return evidence


def bind_evidence(metadata, files, gate, origin):
    if gate.startswith("package-") and native_packages(metadata["source"]["version"]):
        require(RUNTIME_EVIDENCE not in files and "collector-parallel.json" not in files,
                "Python package evidence in a native release")
        return
    if gate in RUNTIME_TARGETS:
        require(RUNTIME_EVIDENCE in files, "Missing runtime preparation proof")
        metadata["runtime_preparation"] = validate_evidence(
            gate, json.loads(files[RUNTIME_EVIDENCE]), origin, metadata["files"])


def runtime_pair(proofs):
    """Combine independently verified receipts; a clean fallback needs no pin."""
    version = proofs["core"]["receipt"]["source"]["version"]
    pair = {target: proofs[gate]["receipt"]["manifest"]["runtime_preparation"]
        for gate, target in runtime_targets(version).items()}
    restored = [entry for entry in pair.values() if entry["mode"] == "restored"]
    if len(restored) == 2:
        linux, mac = restored
        require(linux["producer"] == mac["producer"],
            "Restored runtimes must share a successful producer run and attempt")
        require(linux["artifact_id"] != mac["artifact_id"]
            and linux["artifact_sha256"] != mac["artifact_sha256"]
            and linux["input_sha256"] != mac["input_sha256"],
            "Distinct targets require independent runtime artifacts and inputs")
    return pair
