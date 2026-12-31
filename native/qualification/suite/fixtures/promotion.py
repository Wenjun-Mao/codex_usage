"""Run the real validation and file-check entrypoints against memory-only Git data."""
from contextlib import redirect_stdout
import io
import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
from unittest.mock import patch

import qualification as cli
from publication_fixture import PublicationFixture
from journal_fixture import JournalFixture
from release import policy


def dispatch(params, directory):
    api = PublicationFixture(probe=params.get("probe", False))
    api.run_data.update(params.get("run", {}))
    api.publication.update(params.get("publication", {}))
    api.publisher_tree.update(params.get("publisherTree", {}))
    if gate := params.get("job"):
        api.job_rows[gate].update(params["jobData"])
    if gate := params.get("marker"):
        api.bodies[f"{api.prefix}/actions/jobs/{api.job_rows[gate]['id']}/logs"] = b""
    if gate := params.get("gate"):
        api.rewrite_receipt(gate, lambda receipt: receipt.update(params["receipt"]))
    if artifact := params.get("artifact"):
        matched = next(a for a in api.uploads if a["name"].startswith(artifact + "-"))
        matched.update(params["fields"])
    original = api.raw

    def raw(endpoint):
        for prefix, data in params.get("responses", {}).items():
            if prefix in endpoint:
                return policy.canonical(data)
        return original(endpoint)

    api.raw = raw
    ref = "refs/tags/v" + api.source["version"]
    environment = {"GITHUB_ACTIONS": "true", "GITHUB_JOB": "publish", "GITHUB_RUN_ID": "88",
                   "GITHUB_RUN_ATTEMPT": "1", "GITHUB_SHA": api.source["sha"], "GITHUB_REF": ref,
                   **params.get("env", {})}
    with patch.dict(os.environ, environment), patch.multiple(cli,
            proof_reader=lambda *args, **kwargs: api.reader(),
            contract_identity=lambda *_: api.source["contract"],
            contract_blobs=lambda *_: api.blobs.copy()), patch.object(cli, "subprocess",
            SimpleNamespace(run=lambda *args, **kwargs: SimpleNamespace(stdout=api.publisher_sha))):
        cli.main(["validate-publication", "--run", "77", "--attempt", "1",
            "--ref", params.get("ref", ref), "--promotion-run", "88", "--promotion-attempt", "1",
            "--output", str(directory)])
        path = directory / "qualified.json"
        data = json.loads(path.read_bytes())
        if "proof" in params:
            path.write_bytes(policy.canonical({**data, **params["proof"]}))
        if target := params.get("append"):
            policy.require(target in policy.TARGETS, "Foreign target")
            with (directory / f"codex-usage-companion-{target}.vsix").open("ab") as handle:
                handle.write(b"changed bytes")
        cli.main(["check-files", "--directory", str(directory)])
        return {"status": data["status"], "targets": sorted(data["manifest"]["packages"]),
                "publisher": data["promotion"]["publisher_sha"]}


def promotion(params):
    with TemporaryDirectory() as work, redirect_stdout(io.StringIO()):
        return dispatch(params or {}, Path(work))


def journal(params):
    fixture = JournalFixture()
    journal = fixture.journal
    accepted = {}
    pending = {}
    for command, label, *args in params:
        if command == "prepare":
            pending[label] = journal.candidate(fixture.event(*args))
        elif command == "anchor":
            accepted[label] = journal.anchor(pending[label])
        elif command == "verify":
            journal.witness(accepted[label]["commit"], fixture.event(*args)["intent"])
        elif command == "edit":
            pending[label]["record"]["event"]["intent"].update(args[0])
        else:
            raise ValueError("Unknown journal operation")
    return [row["event"]["intent"]["target"] for row in journal.read()["records"]]
