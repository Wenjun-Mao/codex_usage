"""Validate original producer execution, not copied latest-attempt job records."""
from concurrent.futures import ThreadPoolExecutor
from copy import deepcopy
from hashlib import sha256
from itertools import batched, groupby
import json
import re

from verification.visual_cases import validate_inventory
from verification.hover_measurements import validate_summary
from verification.hover_process import validate_process
from run_visual_suite import SCRIPTS

from .archives import inspect_payload
from .policy import GATES, JOBS, REPOSITORY, SCHEMA, TARGETS, WORKFLOW, canonical, digest, positive, require
from .producer import MARKER, artifact_name, validate_payload
from .git_journal import Journal
from .latency_context import timing_fields, validate_context, validate_timing_fields
from .runtime_proof import runtime_targets, runtime_pair, validate_evidence

GATE_READ_WORKERS = 3


def _receipt_key(gate, artifact_id, artifact_digest):
    require(isinstance(gate, str) and gate in JOBS, "Unknown producer gate")
    return gate, positive(artifact_id), digest(artifact_digest)


def _ordered_proofs(gates, inspect):
    # Drain each bounded batch in input order, including validation failures.
    # Hover reads live journal heads; run it alone on the caller's thread.
    proofs = {}
    with ThreadPoolExecutor(max_workers=GATE_READ_WORKERS) as pool:
        for live, group in groupby(gates, key=lambda gate: gate == "visual-hover"):
            if live:
                for gate in group:
                    proofs[gate] = inspect(gate)
            else:
                for batch in batched(group, GATE_READ_WORKERS):
                    proofs.update(zip(batch, pool.map(inspect, batch), strict=True))
    return proofs


def unique_job(jobs, name):
    matches = [job for job in jobs if job.get("name") == name]
    require(len(matches) == 1, f"Missing or duplicate required job: {name}")
    job = matches[0]
    require(job.get("status") == "completed" and job.get("conclusion") == "success"
        and job.get("started_at") and job.get("completed_at"), f"Unsuccessful required job: {name}")
    return job


def check_run(run, attempt, *, completed=True):
    require(run.get("repository", {}).get("full_name") == REPOSITORY
        and run.get("head_repository", {}).get("id") == run["repository"]["id"], "Untrusted repository/fork")
    require(run.get("event") == "workflow_dispatch" and run.get("path") == WORKFLOW
        and run.get("head_branch") == "main", "Untrusted qualification event/workflow/ref")
    require(positive(run.get("run_attempt")) == positive(attempt), "Superseded or unknown selected attempt")
    if completed:
        require(run.get("status") == "completed" and run.get("conclusion") == "success", "Qualification run is not successful")


def check_source(source, run, contract, version):
    require(source == {"repository": REPOSITORY, "repository_id": run["repository"]["id"],
        "sha": run["head_sha"], "version": version, "contract": contract, "workflow": WORKFLOW,
        "probe": source.get("probe")}, "Untrusted source/contract identity")
    require(type(source["probe"]) is bool, "Invalid probe declaration")


def check_marker(log, expected):
    markers = []
    log = re.sub(r"\x1b\[[0-?]*[ -/]*[@-~]", "", log)
    for line in log.splitlines():
        match = re.fullmatch(r"(?:[0-9T:.Z+-]+\s+)?" + re.escape(MARKER) + r"(\{.*\})", line)
        if match:
            markers.append(json.loads(match[1]))
    require(markers == [expected], "Producer receipt lacks a unique original-job log marker")


class Proofs:
    def __init__(self, api, run_id, attempt, contract, version, blobs, *, completed=True, journal=None):
        self.api, self.run_id, self.attempt = api, positive(run_id), positive(attempt)
        self.run = api.run(self.run_id)
        check_run(self.run, self.attempt, completed=completed)
        actual = api.contract_tree(self.run["head_sha"])
        require(blobs and all(actual.get(name) == value for name, value in blobs.items()),
            "Qualification source Git tree differs from trusted contract files")
        self.contract, self.version = contract, version
        self.selected_jobs = api.jobs(self.run_id, self.attempt)
        self.inventory = api.artifacts(self.run_id)
        self._packages = {}
        self.runtime_preparation = None
        self.journal = journal or Journal(api)

    def receipt(self, gate, artifact_id, artifact_digest, *, payload=False):
        require(type(payload) is bool, "Invalid payload selection")
        key = _receipt_key(gate, artifact_id, artifact_digest)
        proof = self._packages.get(key)
        if proof is None:
            proof = self._read_receipt(*key)
        files = self._payload(proof) if payload else None
        if gate.startswith("package-"):
            # Keep only the private, verified declaration in this reader. Callers
            # may mutate their copy; a later upgrade always reopens the payload.
            self._packages[key] = proof
            proof = deepcopy(proof)
        return {**proof, "files": files}

    def _read_receipt(self, gate, artifact_id, artifact_digest):
        record, archive = self.api.artifact(artifact_id, artifact_digest, self.run)
        require(set(archive) == {"receipt.json"}, "Foreign receipt archive")
        receipt_data = archive["receipt.json"]
        receipt = json.loads(receipt_data)
        require(type(receipt.get("schema")) is int and receipt["schema"] == SCHEMA and receipt.get("gate") == gate and gate in JOBS,
            "Foreign receipt contract/gate")
        check_source(receipt["source"], self.run, self.contract, self.version)
        origin = receipt["origin"]
        attempt = positive(origin["attempt"])
        require(origin.get("run") == self.run_id and attempt <= self.attempt
            and origin.get("job_name") == JOBS[gate]
            and origin.get("job_key") == ("package" if gate.startswith("package-") else
                "visual" if gate.startswith("visual-") else gate), "Foreign producer run/attempt/job")
        require(record["name"] == artifact_name("receipt", gate, self.run_id, attempt), "Foreign receipt artifact name")
        original = unique_job(self.api.jobs(self.run_id, attempt), JOBS[gate])
        selected = unique_job(self.selected_jobs, JOBS[gate])
        require((original["started_at"], original["completed_at"]) ==
            (selected["started_at"], selected["completed_at"]), "Stale producer evidence after a newer execution")
        check_marker(self.api.logs(original["id"]), {"gate": gate, "run": self.run_id, "attempt": attempt,
            "receipt_id": artifact_id, "receipt_digest": artifact_digest})
        uploaded = receipt["payload"]
        positive(uploaded["id"])
        digest(uploaded["digest"])
        matches = [row for row in self.inventory if row["id"] == uploaded["id"]]
        require(len(matches) == 1 and matches[0]["name"] == artifact_name("payload", gate, self.run_id, attempt)
            and matches[0]["expired"] is False and matches[0]["digest"] == "sha256:" + uploaded["digest"],
            "Missing, expired or foreign producer payload")
        manifest = receipt["manifest"]
        require(type(manifest.get("schema")) is int and manifest["schema"] == SCHEMA and manifest.get("gate") == gate
            and manifest.get("source") == receipt["source"], "Foreign payload declaration")
        if gate in runtime_targets(self.version):
            validate_evidence(gate, manifest.get("runtime_preparation"), origin, manifest["files"])
        if gate.startswith("visual-"):
            children = [child for child, *_ in SCRIPTS[gate.removeprefix("visual-")]]
            require(set(manifest.get("visual", {})) == set(children), "Missing required visual suite")
            for child in children:
                validate_inventory(manifest["visual"][child], child)
                if child == "hover":
                    policy = validate_context(manifest["visual"][child].get("timing_context"),
                        source=receipt["source"], origin=origin, journal=self.journal)
                    validate_summary(manifest["visual"][child].get("observation_summary"), policy=policy)
                    validate_process(manifest["visual"][child].get("process"))
        return {"receipt_id": artifact_id, "receipt_digest": artifact_digest,
            "receipt_sha256": sha256(receipt_data).hexdigest(), "originating_attempt": attempt,
            "producer_job_id": original["id"], "selected_job_id": selected["id"],
            "receipt": receipt}

    def _payload(self, proof):
        receipt = proof["receipt"]
        gate, uploaded = receipt["gate"], receipt["payload"]
        _, transport = self.api.artifact(uploaded["id"], uploaded["digest"], self.run)
        require(set(transport) == {"payload.zip"}, "Foreign payload archive")
        metadata, files = inspect_payload(transport["payload.zip"], gate, receipt["source"])
        journal = self.journal if gate == "visual-hover" else None
        require(validate_payload(metadata, files, gate, origin=receipt["origin"], journal=journal)
            == receipt["manifest"], "Producer payload/declaration mismatch")
        return files

    def _latest(self, gate):
        unique_job(self.selected_jobs, JOBS[gate])
        candidates = []
        for row in self.inventory:
            match = re.fullmatch(r"receipt-" + re.escape(gate) + rf"-r{self.run_id}-a([1-9][0-9]*)", row["name"])
            if match and int(match[1]) <= self.attempt:
                candidates.append((int(match[1]), row))
        require(candidates, f"Missing producer receipt: {gate}")
        latest = max(attempt for attempt, _ in candidates)
        matches = [row for attempt, row in candidates if attempt == latest]
        require(len(matches) == 1, "Ambiguous producer receipt")
        row = matches[0]
        require(isinstance(row.get("digest"), str) and row["digest"].startswith("sha256:"),
            "Missing immutable receipt digest")
        return _receipt_key(gate, row["id"], row["digest"].removeprefix("sha256:"))

    def resolve(self, gate, *, payload=False):
        return self.receipt(*self._latest(gate), payload=payload)

    @staticmethod
    def reference(proof):
        return {key: value for key, value in proof.items() if key not in ("receipt", "files", "selected_job_id")}

    def freeze(self):
        def inspect(gate):
            proof = self._read_receipt(*self._latest(gate))
            self._payload(proof)
            return proof

        self._packages.clear()
        self.runtime_preparation = None
        proofs = _ordered_proofs(GATES, inspect)
        sources = [proof["receipt"]["source"] for proof in proofs.values()]
        require(all(source == sources[0] for source in sources), "Mixed qualification sources")
        runtime_pair(proofs)
        reference = proofs["visual-hover"]["receipt"]["manifest"]["visual"]["hover"]["timing_context"]["binding"]
        return {"schema": SCHEMA, "source": sources[0], "run": self.run_id,
            **timing_fields(sources[0], reference, journal=self.journal),
            "originating_attempt": self.attempt,
            "gates": {gate: self.reference(proof) for gate, proof in proofs.items()},
            "packages": {target: proofs[f"package-{target}"]["receipt"]["manifest"]["package"] for target in TARGETS}}

    def hosted(self):
        self._packages.clear()
        self.runtime_preparation = None
        hosted = self.resolve("hosted", payload=True)
        files = hosted["files"]
        require("hosted.json" in files, "Missing frozen hosted manifest")
        manifest = json.loads(files["hosted.json"])
        require(manifest.get("schema") == SCHEMA and manifest.get("source") == hosted["receipt"]["source"]
            and manifest.get("run") == self.run_id and set(manifest.get("gates", {})) == set(GATES),
            "Foreign or incomplete hosted manifest")

        def inspect(gate):
            reference = manifest["gates"][gate]
            proof = self._read_receipt(*_receipt_key(gate, reference["receipt_id"], reference["receipt_digest"]))
            if gate == "visual-hover":
                self._payload(proof)
            require(canonical(self.reference(proof)) == canonical(reference), "Frozen producer identity mismatch")
            if gate == "visual-hover":
                context = proof["receipt"]["manifest"]["visual"]["hover"]["timing_context"]
                require(validate_timing_fields(manifest, journal=self.journal) == timing_fields(
                    manifest["source"], context["binding"], journal=self.journal),
                    "Frozen timing policy differs from raw producer proof")
            return proof

        proofs = _ordered_proofs(manifest["gates"], inspect)
        self.runtime_preparation = runtime_pair(proofs)
        for target in TARGETS:
            gate = f"package-{target}"
            proof = proofs[gate]
            self._packages[(gate, proof["receipt_id"], proof["receipt_digest"])] = proof
        return hosted, manifest
