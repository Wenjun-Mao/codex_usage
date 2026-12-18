"""Optional differential oracle. Runs only inside the Rust disposable fixture."""
import fcntl
import http.client
import json
import os
import sys
from datetime import datetime, timedelta
from math import isfinite
from pathlib import Path
from types import SimpleNamespace
from urllib.request import ProxyHandler, build_opener, install_opener

sys.path.insert(0, sys.argv[1])

from codex_usage.agent_api import AgentHttpServer
from codex_usage.agent_client import AgentClient
from codex_usage.agent_settings import load_agent_settings
from codex_usage.companion_contract import CompanionError
from codex_usage.sqlite_runtime import RELEASE_SOURCE_ID, RELEASE_VERSION

home = Path(os.environ["CODEX_HOME"])
assert home == Path.cwd() / "home"
install_opener(build_opener(ProxyHandler({})))
client = AgentClient.from_descriptor(home / ".codex-usage/agent.json")
descriptor = client.descriptor
assert descriptor.parent_pid == os.getppid()
assert descriptor.launch_id == "e" * 48
assert descriptor.process_owner == "transient"
assert descriptor.codex_home == str(home)
with (home / ".codex-usage/agent.lock").open("rb") as lock:
    try:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        pass
    else:
        raise AssertionError("Rust lock did not exclude Python flock")

settings = load_agent_settings()
assert client.get("/v1/settings") == settings.to_dict()


class Reference:
    def status_payload(self):
        return dict(
            agent_pid=descriptor.pid,
            api_version=1,
            codex_home=str(home),
            capture_running=False,
            next_capture_seconds=None,
            dirty_paths=0,
            capabilities=["custom-report-range"],
            ledger_revision=22,
            coverage={},
            # StorageMaintenance.status() after the empty fixture's startup
            # checkpoint. Only the actual clock readings vary by invocation.
            storage_maintenance=dict(
                pending=False, running=False, reclaim_pending=False,
                runtime=dict(version=RELEASE_VERSION, source_id=RELEASE_SOURCE_ID),
                runtime_error=None,
                last_result=dict(
                    outcome="absent", mode="PASSIVE", busy=None, log_frames=None,
                    checkpointed_frames=None, wal_before=0, wal_after=0,
                    main_growth_reservation=0, free_bytes=None,
                ),
            ),
        )

    def companion_query(self, query):
        if query.get("kind") == "private":
            raise RuntimeError("SECRET")
        raise CompanionError("selection_expired")

    def report(self, **kwargs):
        return SimpleNamespace(to_dict=lambda: {"keys": kwargs["project_keys"]})


def probe(port, method, route, body, extra):
    headers = {"Authorization": "Bearer " + descriptor.token, **extra}
    connection = http.client.HTTPConnection("127.0.0.1", port, timeout=3)
    try:
        connection.request(method, route, body=body, headers=headers)
        response = connection.getresponse()
        assert response.getheader("Cache-Control") == "no-store"
        assert response.getheader("X-Content-Type-Options") == "nosniff"
        payload = json.loads(response.read())
        if port == descriptor.port and response.status == 200 and route in ("/v1/health", "/v1/status"):
            status = payload["status"] if route == "/v1/health" else payload
            last = status["storage_maintenance"]["last_result"]
            completed = datetime.fromisoformat(last.pop("completed_at"))
            assert completed.utcoffset() == timedelta(0)
            seconds = last.pop("seconds")
            assert isinstance(seconds, float) and isfinite(seconds) and seconds >= 0
        if route.startswith("/v1/report?"):
            payload = payload.get("keys") or payload["query"]["project_key"]
        return response.status, payload
    finally:
        connection.close()


reference = Reference()
reference.settings = settings
server = AgentHttpServer(reference, token=descriptor.token)
server.start()
try:
    for case in [
        ("GET", "/v1/health", None, {}),
        ("GET", "/v1/status", None, {}),
        ("GET", "/v1/settings", None, {}),
        ("GET", "/v1/unknown", None, {}),
        ("GET", "/v1/status", None, {"Origin": "null"}),
        ("GET", "/v1/status", None, {"Authorization": "wrong"}),
        ("GET", "/v1/status", None, {"Host": "invalid.example"}),
        ("GET", "/v1/report?project_key=one+two&project_key=%2F&project_key=", None, {}),
        ("POST", "/v1/companion/query", "{}", {}),
        ("POST", "/v1/companion/query", '{"kind":"private"}', {}),
    ]:
        assert probe(server.port, *case) == probe(descriptor.port, *case), case[:2]
finally:
    server.stop()

updated = client.post("/v1/settings", {"theme": "night", "timezone": " UTC "})
assert updated == load_agent_settings().to_dict()
assert client.post("/v1/capture", {})["outcome"] == "success"
