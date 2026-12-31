"""Enabled publication entrypoints with real validators and in-memory transports."""
from copy import deepcopy

from qualification_fixture import FixtureAPI, policy
from native_qualification_fixture import native_evidence
from importlib import import_module as load_tool

history = load_tool("release.publication_history")


class PublicationFixture(FixtureAPI):
    publisher_sha = "d"*40

    def __init__(self, *, probe=False):
        version = policy.package_version()
        super().__init__(version=version, probe=probe)
        manifest = self.reader().freeze()
        self.add_gate("hosted", {"hosted.json": policy.canonical(manifest)})
        hosted, manifest = self.reader().hosted()
        evidence = native_evidence(hosted, manifest, manifest["packages"]["darwin-arm64"])
        self.add_gate("native", {"evidence.json": policy.canonical(evidence),
            "host.json": policy.canonical({**policy.HOST, "executable_sha256": "e"*64})})
        self.publisher_tree = self.blobs.copy()
        self.publication = {**self.run_data, "id": 88, "workflow_id": self.journal.config["workflow_id"],
            "path": policy.PROMOTION_WORKFLOW, "head_branch": "v" + version, "run_attempt": 1}
        self.validation_job = {"id": 5000, "name": "Validate qualification", "status": "completed",
            "conclusion": "success", "started_at": "2026-10-15T00:00:00Z",
            "completed_at": "2026-10-15T00:00:10Z"}

    def raw(self, endpoint):
        if endpoint == f"{self.prefix}/actions/runs/88":
            return policy.canonical(self.publication)
        if endpoint == f"{self.prefix}/git/ref/tags/v{self.source['version']}":
            return policy.canonical({"object": {"type": "commit", "sha": self.source["sha"]}})
        if endpoint == f"{self.prefix}/compare/{self.source['sha']}...main":
            return policy.canonical({"merge_base_commit": {"sha": self.source["sha"]}, "status": "identical"})
        return super().raw(endpoint)

    def contract_tree(self, source_sha):
        return self.publisher_tree.copy() if source_sha == self.publisher_sha else super().contract_tree(source_sha)

    def jobs(self, run_id, attempt):
        return [deepcopy(self.validation_job)] if run_id == 88 else super().jobs(run_id, attempt)

    def logs(self, job_id):
        return history.CHECKOUT + self.publisher_sha + "\n" if job_id == 5000 else super().logs(job_id)
