"""Source oracle. No runtime startup, watcher, capture, or CLI discovery."""

import os
import secrets
import sys
from pathlib import Path
from time import monotonic


def main():
    started = monotonic()

    def stage(name):
        # Keep diagnostics off the private stdout handshake.
        print(f"Reference server {name} at {monotonic() - started:.3f}s", file=sys.stderr, flush=True)

    stage("checking snapshot")
    root = Path.cwd()
    profile = root / "reference"
    home = profile / "codex"
    if not (
        root.parent == Path("/tmp").resolve()
        and root.name.startswith("cu-report-")
        and root.stat().st_mode & 0o777 == 0o700
        and (root / ".codex-usage-sandbox").read_bytes() == b"codex-usage-test-v1\n"
        and Path(os.environ["CODEX_HOME"]).resolve() == home
        and Path(os.environ["CODEX_USAGE_DATA_DIR"]).resolve() == profile / "settings"
        and Path(os.environ["HOME"]).resolve() == profile / "home"
        and (home / ".codex-usage/usage-ledger.sqlite3").is_file()
    ):
        raise RuntimeError("expected a private snapshot")
    sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "src"))
    stage("importing")
    from codex_usage.agent_api import AgentHttpServer
    from codex_usage.agent_runtime import CodexUsageAgent

    stage("initializing")
    reference = CodexUsageAgent()
    if reference.codex_home != home:
        raise RuntimeError("wrong oracle home")
    token = secrets.token_hex(32)
    stage("binding loopback")
    server = AgentHttpServer(reference, token=token)
    server.start()
    try:
        print(server.port, token, flush=True)
        stage("ready")
        sys.stdin.readline()
    finally:
        server.stop()
        reference._lane.close()


if __name__ == "__main__":
    main()
