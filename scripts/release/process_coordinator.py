"""Thin orchestration over independent qualification, publisher and public proof."""
import json
import sys

from .github import GitHub
from .policy import WORKFLOW, PROMOTION_WORKFLOW, canonical, fingerprint, positive, require
from .process_candidate import assert_remote_main, unchanged
from .process_preflight import preflight
from .process_receipts import checked_public, pinned_verification, write_receipt
from .process_runs import WorkflowFailed, dispatch, finish, fresh_run, require_normal_qualification
from .process_state import Pending, atomic_bytes, atomic_json, command
from .process_tag import ensure_tag
from .process_timings import comparison, workflow_timing


class Coordinator:
    def __init__(self, progress, *, api=None, run_command=command, seconds=1800):
        self.progress, self.api = progress, api or GitHub()
        self.command, self.seconds = run_command, seconds

    def workflow(self, name, *, workflow, ref, fields=None, allow=False):
        dispatch(self.progress, self.api, name, workflow=workflow, ref=ref, fields=fields,
            allow=allow, run_command=self.command)
        try:
            run = finish(self.progress, self.api, name, seconds=self.seconds)
        except WorkflowFailed as failure:
            self._failed_timing(name, failure.run)
            raise
        jobs = self.api.jobs(run["id"], run["run_attempt"])
        timing = workflow_timing(run, jobs)
        self.progress.data.setdefault("workflows", {})[name] = timing
        self.progress.save()
        return run, jobs

    def _failed_timing(self, name, run):
        # Best-effort diagnostics cannot turn failure into success or trigger a retry.
        try:
            timing = workflow_timing(run, self.api.jobs(run["id"], run["run_attempt"]))
        except Exception as error:
            timing = {**workflow_timing(run, None), "unavailable": type(error).__name__}
        self.progress.data.setdefault("workflows", {})[name] = timing
        self.progress.save()

    def inspect(self, run, attempt):
        directory = self.progress.directory / "inspection"
        self.command([sys.executable, "scripts/qualification.py", "inspect", "--run", run,
            "--attempt", attempt, "--output", directory, "--runtime-timing"])
        qualified = json.loads((directory / "qualified.json").read_text())
        require(qualified.get("status") == "qualified-not-published"
            and qualified["manifest_sha256"] == fingerprint(qualified["manifest"])
            and qualified["manifest"]["source"] == qualified["source"]
            and all(qualified["source"].get(k) == v for k, v in self.progress.candidate.items())
            and qualified["source"].get("probe") is False and qualified["qualification_run"] == run
            and qualified["qualification_attempt"] == attempt, "Independent inspection source/run differs")
        return qualified

    def prepare(self, base, *, reuse=None, allow=True, with_dry_run=False, runtime_pilot=False):
        require(allow or not with_dry_run, "Resume cannot dispatch a new dry run")
        if "promotion" in self.progress.data["operations"]:
            raise Pending("Publication was already requested; resume its observation instead")
        operations = self.progress.data["operations"]
        if with_dry_run and "dry-run" in operations:
            qualification = operations.get("qualification", {})
            fields = operations["dry-run"]["fields"]
            if not qualification.get("run") or fields != {"qualification_run": str(qualification["run"]),
                    "qualification_attempt": str(qualification.get("attempt")), "dry_run": "true"}:
                raise Pending("Prior dry-run intent differs; resume its original directory before any dispatch")
        unchanged(self.progress.candidate)
        if not self.progress.data["operations"].get("qualification"):
            if not allow:
                raise Pending("No qualification dispatched; explicit prepare is required")
            with self.progress.phase("local-preflight"):
                result = preflight(base, self.progress.directory, reuse=reuse, run_command=self.command)
            self.progress.data["preflight"] = result
            self.progress.save()
        unchanged(self.progress.candidate)
        assert_remote_main(self.api, self.progress.candidate)
        fields = {"runtime_pilot": "true"} if runtime_pilot else {}
        run, _ = self.workflow("qualification", workflow=WORKFLOW, ref="main", fields=fields, allow=allow)
        with self.progress.phase("qualification-inspection"):
            qualified = self.inspect(run["id"], run["run_attempt"])
        self.progress.mark("qualified-not-published")
        if with_dry_run:
            # Consume only this invocation's independent check, never an on-disk hint.
            unchanged(self.progress.candidate)
            assert_remote_main(self.api, self.progress.candidate)
            self._match_dry_run(run["id"], run["run_attempt"], qualified, allow=True)
        else:
            self.summary()
        return run

    def dry_run(self, run, attempt, *, allow=False):
        if allow:
            unchanged(self.progress.candidate)
            assert_remote_main(self.api, self.progress.candidate)
        with self.progress.phase("independent-inspection"):
            qualified = self.inspect(run, attempt)
        return self._match_dry_run(run, attempt, qualified, allow=allow)

    def _hosted_dry_run(self, run, attempt, *, allow):
        dry, jobs = self.workflow("dry-run", workflow=PROMOTION_WORKFLOW, ref="main",
            fields={"qualification_run": str(run), "qualification_attempt": str(attempt), "dry_run": "true"}, allow=allow)
        require(len(jobs) == 2 and {j["name"]: j["conclusion"] for j in jobs} == {
            "Validate qualification": "success", "Publish qualified packages": "skipped"},
            "Dry-run must validate proof and skip its publisher")
        records = self.api.artifacts(dry["id"])
        name = f"qualification-inspection-r{dry['id']}-a{dry['run_attempt']}"
        matches = [row for row in records if row["name"] == name]
        require(len(matches) == 1, "Missing or duplicate dry-run inspection")
        row = matches[0]
        _, files = self.api.artifact(row["id"], row["digest"].removeprefix("sha256:"), dry)
        require(set(files) == {"qualified.json"}, "Unexpected dry-run inspection contents")
        return dry, files["qualified.json"]

    def _match_dry_run(self, run, attempt, qualified, *, allow):
        dry, evidence = self._hosted_dry_run(run, attempt, allow=allow)
        require(evidence == canonical(qualified), "Independent/hosted inspections differ")
        self.progress.data["selected"] = {"run": run, "attempt": attempt}
        self.progress.save()
        if "promotion" not in self.progress.data["operations"]:
            self.progress.mark("dry-run-complete-not-published")
        self.summary()
        return dry

    def promote(self, run, attempt):
        unchanged(self.progress.candidate)
        require_normal_qualification(fresh_run(self.api, run))
        self.dry_run(run, attempt, allow=True)
        unchanged(self.progress.candidate)
        with self.progress.phase("tag-reconciliation"):
            tag = ensure_tag(self.progress, self.api, allow=True, run_command=self.command)
        self.progress.mark("publication-request-pending")
        published, _ = self.workflow("promotion", workflow=PROMOTION_WORKFLOW, ref=tag,
            fields={"qualification_run": str(run), "qualification_attempt": str(attempt), "dry_run": "false"}, allow=True)
        return self.verify(run, attempt, published["id"], published["run_attempt"])

    def verify(self, run, attempt, promotion, promotion_attempt):
        self.progress.mark("uploaded-public-verification-pending")
        dry, evidence = self._hosted_dry_run(run, attempt, allow=False)
        directory = self.progress.directory / "public"
        with self.progress.phase("public-verification"):
            self.command(["node", "scripts/verify_marketplace_release.cjs", "--qualification-run", run,
                "--qualification-attempt", attempt, "--promotion-run", promotion,
                "--promotion-attempt", promotion_attempt, "--output", directory], timeout=3600)
            public, qualified = checked_public(directory, self.progress.candidate)
            # validate-publication already runs inspect_qualified against fresh GitHub
            # evidence. Compare that full result, excluding only its promotion envelope.
            original = dict(qualified, status="qualified-not-published")
            original.pop("promotion")
            original.pop("tag")
            require(qualified["qualification_run"] == run and qualified["qualification_attempt"] == attempt
                and qualified["promotion"]["run"] == promotion and qualified["promotion"]["attempt"] == promotion_attempt
                and qualified["source"].get("probe") is False and canonical(original) == evidence,
                "Public qualification differs from the selected dry run")
            # Rechecks overwrite public/; the first successful observation must survive them.
            observation = self.progress.data["timings"][-1]
            observation["verified_after_downloads"] = True
            path = directory / "verification-timing.json"
            try:
                timing = json.loads(path.read_text()) if path.is_file() and not path.is_symlink() else None
                if (isinstance(timing, dict) and timing.get("downloadsCompletedAt") == public["verifiedAt"]
                        and timing.get("version") == public["version"] and timing.get("schema") == 1
                        and set(timing) == {"schema", "version", "catalogStartedAt", "catalogReadyAt",
                                            "downloadsCompletedAt", "catalogRequests"}):
                    observation["verification"] = timing
            except (OSError, ValueError):
                pass  # Optional diagnostics are never a publication gate.
        public = pinned_verification(self.progress, public, qualified)
        self.progress.mark("publicly-verified-receipt-pending")
        with self.progress.phase("receipt-generation"):
            path = write_receipt(self.progress, public, qualified, dry)
        self.progress.mark("publicly-verified")
        self.summary()
        return path

    def resume(self, base):
        operations = self.progress.data["operations"]
        if "promotion" in operations:
            op = operations["promotion"]
            run, _ = self.workflow("promotion", workflow=PROMOTION_WORKFLOW,
                ref="v" + self.progress.candidate["version"], fields=op["fields"])
            return self.verify(positive(op["fields"]["qualification_run"]), positive(op["fields"]["qualification_attempt"]),
                run["id"], run["run_attempt"])
        if "dry-run" in operations:
            op = operations["dry-run"]
            self.dry_run(positive(op["fields"]["qualification_run"]), positive(op["fields"]["qualification_attempt"]), allow=False)
            raise Pending("Dry-run reconciled; explicit promote is required to cross the publication boundary")
        fields = operations.get("qualification", {}).get("fields", {})
        return self.prepare(base, allow=False, runtime_pilot=fields.get("runtime_pilot") == "true")

    def summary(self):
        data = {"status": self.progress.data.get("status"), "candidate": self.progress.candidate,
            "phases": self.progress.data["timings"], "workflows": self.progress.data.get("workflows", {})}
        atomic_json(self.progress.directory / "timings.json", data)
        atomic_bytes(self.progress.directory / "timings.md", comparison(data["workflows"]).encode())
