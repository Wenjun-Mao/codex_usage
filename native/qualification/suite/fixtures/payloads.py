"""Bind synthetic payloads to the release validators; accept JSON deltas from Node."""
import json

from qualification_fixture import FixtureAPI, archives, policy, producer, zip_bytes


def payloads(gate, changes):
    api = FixtureAPI(populate=False)
    base = api.gate_files(gate)
    target = gate.removeprefix("package-")
    package = None
    archive = {}
    if gate.startswith("package-"):
        package = archives.package_identity(base["package.vsix"], target, api.source["version"])
        archive = archives.zip_files(base["package.vsix"])
    if not changes:
        exported = {name: json.loads(value) if name.endswith(".json") else value.decode()
                    for name, value in base.items() if name != "package.vsix"}
        if archive:
            exported["package.vsix"] = sorted(archive)
        return exported
    origin = {"run": 77, "attempt": 1, "job_key": "visual"}
    changes_out = []
    for delta in changes:
        files = base.copy()
        for name, data in delta.items():
            if data is None:
                del files[name]
            elif name == "package.vsix":
                members = archive.copy()
                for path, value in data.items():
                    if value is None:
                        del members[path]
                    else:
                        members[path] = value.encode()
                files[name] = zip_bytes(members)
            else:
                files[name] = data.encode() if isinstance(data, str) else policy.canonical(data)
        metadata = {"source": api.source, "files": {k: archives.file_identity(v) for k, v in files.items()}}
        try:
            if package:
                metadata["package"] = archives.package_identity(files["package.vsix"], target, api.source["version"])
            result = producer.validate_payload(metadata, files, gate, origin=origin, journal=api.journal)
        except ValueError as exc:
            changes_out.append({"rejected": str(exc)})
        else:
            changes_out.append(sorted(result))
    return changes_out
