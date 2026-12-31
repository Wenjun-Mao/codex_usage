"""Disposable inputs for editor, runtime and historical journal validators."""
from copy import deepcopy

from journal_fixture import JournalFixture
from native_qualification_fixture import native_evidence
from qualification_fixture import archives, package_bytes, policy
from release import latency_bindings, latency_context, native, runtime_proof


def desktop(request):
    hosted = {"receipt_id": 91, "receipt_digest": "b" * 64}
    package = {"target": "darwin-arm64", "sha256": "a" * 64, "collector_sha256": "e" * 64}
    manifest = {"packages": {"darwin-arm64": package}}
    if "record" not in request:
        return native_evidence(hosted, manifest, package)
    native.validate_native(request["record"], hosted, manifest, package)
    return {"accepted": True}


def timing(request):
    fixture = JournalFixture()
    journal = fixture.journal
    release = "2.12.3"
    source = {**fixture.event()["intent"]["source"], "version": release}
    binding = {
        "slot": {"id": latency_bindings.EXCEPTION_ID, "release_version": release,
                 "max_bindings": 4, "scope": deepcopy(latency_bindings.SCOPE)},
        "purpose": request.get("purpose", "release"), "revision": 1, "supersedes": None,
        "source": {k: source[k] for k in latency_bindings.SOURCE_FIELDS},
        "approval": "Synthetic journal fixture, no external approval",
    }
    binding["slot"]["scope"].update(request.get("scope", {}))

    def anchor(value):
        return journal.anchor(journal.candidate(latency_bindings.binding_event(value, fixture.selected)))

    ack = anchor(binding)
    if target := request.get("intent"):
        event = fixture.event(target)
        identity = archives.package_identity(package_bytes(target, release), target, release)
        event["intent"].update(source=source, package=identity, tag="v" + release,
                               latency_binding={**ack, **request.get("intent_patch", {})})
        journal.anchor(journal.candidate(event))
    if request.get("replace"):
        next_value = dict(binding, revision=2, supersedes=ack["commit"],
                          source={**binding["source"], "sha": "e" * 40})
        anchor(next_value)
    source.update(request.get("source", {}))
    reference = {**ack, **request.get("reference", {})} if request.get("bound", True) else None
    fields = latency_context.timing_fields(source, reference, journal=journal, publication=request.get("publish", True))
    return {"policy": fields["timing_disposition"], "events": len(journal.read()["records"])}


def check(request):
    if request["check"] == "desktop":
        return desktop(request)
    if request["check"] == "timing":
        return timing(request)
    if request["check"] == "runtime":
        raw = policy.canonical(request.get("original", request["record"]))
        return runtime_proof.validate_evidence("core", request["record"], {"run": 77},
                                               {runtime_proof.RUNTIME_EVIDENCE: archives.file_identity(raw)})
    raise ValueError("Unknown assurance fixture")
