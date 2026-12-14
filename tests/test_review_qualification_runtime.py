"""Exercise both pin transports without credentials or an executable runtime."""
from dataclasses import asdict
from hashlib import sha256
from io import BytesIO
import json
import tarfile
from zipfile import ZipFile

import pytest

from release_tooling_support import load_tool

tool = load_tool("review_qualification_runtime")
runtime = load_tool("qualification_runtime")
policy = load_tool("release.policy")
producer = runtime.producer_record(55, 2, "a" * 40)


class Pair(tool.GitHub):
    def __init__(self, home, *, defect=None):
        super().__init__()
        self.record = {"id": 55, "path": runtime.PRODUCER, "head_branch": "main", "event": "workflow_dispatch",
            "head_sha": producer["source"], "head_repository": {"id": 123}, "created_at": "2026-12-01T12:00:00Z",
            "repository": {"id": 123, "full_name": policy.REPOSITORY}, "status": "completed",
            "updated_at": "2026-12-01T12:10:00Z", "conclusion": "success", "run_attempt": 2}
        self.tree = tool.contract_blobs()
        self.rows, self.pins, self.responses, self.downloads = [], {}, {}, []
        for i, (target, platform) in enumerate(runtime.TARGETS.items(), 1):
            self.rows.append({"id": i, "run_id": 55, "run_attempt": 2, "name": f"Clean runtime ({target})",
                "head_sha": producer["source"], "conclusion": "success", "status": "completed",
                "created_at": self.record["created_at"], "started_at": "2026-12-01T12:00:05Z",
                "completed_at": self.record["updated_at"], "steps": []})
            inputs = {"target": target, "platform": list(platform),
                "image": {"RUNNER_ARCH": platform[1], "RUNNER_OS": platform[0],
                    "ImageOS": "example", "ImageVersion": "version"},
                "sources": [asdict(s) for s in (runtime.SQLITE, runtime.PYTHON, runtime.OPENSSL)],
                "builder": {p: runtime.file_sha(policy.ROOT / p) for p in runtime.INPUT_FILES}}
            if defect == "inputs":
                inputs["builder"][runtime.PRODUCER] = "e" * 64
            if defect == "image":
                inputs["image"].pop("ImageOS")
            install = home / target / "install"
            install.mkdir(parents=True)
            (install / "stub").write_text("not executable")
            bundle = home / target / runtime.BUNDLE
            runtime.pack(install, bundle, inputs, producer)
            data = BytesIO()
            with ZipFile(data, "w") as outer:
                outer.write(bundle, arcname=runtime.BUNDLE)
            raw = data.getvalue()
            hashed = sha256(raw).hexdigest()
            self.pins[target] = f"{i}:{hashed}"
            url = f"{self.prefix}/actions/artifacts/{i}"
            self.responses[url] = policy.canonical({"id": i, "expired": False, "size_in_bytes": len(raw),
                "name": runtime.artifact_name(target, producer, policy.fingerprint(inputs)),
                "digest": "sha256:" + hashed, "workflow_run": {"id": 55, "head_sha": producer["source"],
                    "repository_id": 123, "head_repository_id": 123}})
            self.responses[url + "/zip"] = raw

    def contract_tree(self, sha):
        assert sha == producer["source"]
        return self.tree

    def raw(self, endpoint):
        if endpoint.endswith("/runs/55"):
            return policy.canonical(self.record)
        if "/attempts/2/jobs?" in endpoint:
            return policy.canonical({"jobs": self.rows, "total_count": len(self.rows)})
        if endpoint.endswith("/zip"):
            self.downloads.append(endpoint)
        return self.responses[endpoint]


def test_review_is_read_only_and_resolves_both_pins(tmp_path, monkeypatch):
    api = Pair(tmp_path)
    monkeypatch.setattr(runtime, "verify_runtime", lambda *args: pytest.fail("executing downloaded code"))
    summary = tool.review(api, 55, 2, producer["source"], api.pins)
    assert len(api.downloads) == 2 and summary["producer"] == producer
    assert set(summary["targets"]) == set(api.pins)
    assert summary["timing"]["wall_seconds"] == 600 and summary["timing"]["concurrent_runner_seconds"] == 1190
    assert summary["purpose"] == "runtime-review-only"


@pytest.mark.parametrize("link_mode", [0o755, 0o777])
@pytest.mark.parametrize("tamper", [None, "mode", "bytes", "target"])
def test_cross_platform_review_uses_archived_modes_without_host_extraction(tmp_path, monkeypatch, link_mode, tamper):
    Pair(tmp_path)
    with tarfile.open(tmp_path / "linux-core" / runtime.BUNDLE) as original:
        manifest = json.load(original.extractfile("runtime.json"))
    manifest["tree"]["current"] = {"mode": link_mode, "kind": "link", "target": "stub"}
    if tamper == "target":
        manifest["tree"]["current"]["target"] = "different"
    output = BytesIO()
    with tarfile.open(fileobj=output, mode="w:gz") as archive:
        payload = policy.canonical(manifest)
        meta = tarfile.TarInfo("runtime.json")
        meta.size = len(payload)
        archive.addfile(meta, BytesIO(payload))
        directory = tarfile.TarInfo("install")
        directory.type, directory.mode = tarfile.DIRTYPE, manifest["tree"]["."]["mode"]
        archive.addfile(directory)
        file = tarfile.TarInfo("install/stub")
        contents = b"not executable" if tamper != "bytes" else b"other contents"
        file.mode, file.size = manifest["tree"]["stub"]["mode"], len(contents)
        archive.addfile(file, BytesIO(contents))
        link = tarfile.TarInfo("install/current")
        link.type, link.linkname = tarfile.SYMTYPE, "stub"
        link.mode = link_mode if tamper != "mode" else link_mode ^ 0o022
        archive.addfile(link)
    monkeypatch.setattr(tarfile.TarFile, "extractall", lambda *a, **k: pytest.fail("must not extract"))
    args = (output.getvalue(), "linux-core", policy.fingerprint(manifest["inputs"]), producer)
    if tamper:
        with pytest.raises(ValueError, match="inventory differs"):
            tool._bundle_inputs(*args)
    else:
        assert tool._bundle_inputs(*args) == manifest["inputs"]


@pytest.mark.parametrize("fault", ["copied", "failed", "partial", "tree", "source", "swapped", "wrong-pin",
    "stale", "inputs", "image", "tamper", "rerun-during-review"])
def test_mixed_or_stale_pins_fail_review(tmp_path, fault):
    api = Pair(tmp_path, defect=fault)
    if fault == "copied":
        api.rows[0]["run_attempt"] = 1
    elif fault == "failed":
        api.rows[1]["conclusion"] = "failure"
    elif fault == "partial":
        api.rows.pop()
    elif fault == "tree":
        api.tree[runtime.PRODUCER] = "b" * 40
    elif fault == "source":
        api.record["head_sha"] = "b" * 40
    elif fault == "stale":
        api.record["run_attempt"] += 1
    elif fault == "wrong-pin":
        api.pins["linux-core"] = "1:" + "0" * 64
    elif fault == "swapped":
        api.pins["linux-core"] = api.pins["macos-package"]
    elif fault == "tamper":
        api.responses[f"{api.prefix}/actions/artifacts/1/zip"] += b"tampered"
    elif fault == "rerun-during-review":
        raw = api.raw
        def change(endpoint):
            if endpoint.endswith("/artifacts/2/zip"):
                api.record["run_attempt"] += 1
            return raw(endpoint)
        api.raw = change
    with pytest.raises(ValueError):
        tool.review(api, 55, 2, producer["source"], api.pins)
    if fault not in ("inputs", "image", "tamper", "rerun-during-review"):
        assert not api.downloads
