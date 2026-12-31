"""Isolated script-free VS Code OOPIF DOM and real mouse/keyboard acceptance."""
import argparse
import asyncio
from datetime import UTC, datetime, timedelta
import hashlib
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
from tempfile import TemporaryDirectory
import time
from urllib.parse import unquote

from playwright.async_api import async_playwright
from release.process_state import atomic_json

from check_speed_webview import disposable_command, finish_native_input, stop_owned_host, wait_cdp_endpoint
from speed_native_target import NativeSpeedTarget, attach_speed_target, attributes, node_text, nodes, wait_native_state
from usage_breakdown_fixture import breakdown_home
from breakdown_native_hover import check_native_hover
from theme_native_journey import theme_journey
from release.native import bind_evidence, prepare_extension
from release.native_actions import validate_actions


def decode(uri):
    assert uri.startswith("command:codexUsage.navigateBreakdown?")
    return json.loads(unquote(uri.split("?", 1)[1]))[0]


class BreakdownTarget(NativeSpeedTarget):
    chart_class = "usage-breakdown"

    async def state(self, _decode):
        chart = await self.chart()
        if chart is None:
            return None
        return {"scope": attributes(chart)["data-scope"], "state": json.loads(attributes(chart)["data-state"])}

    async def screenshot(self, path):
        document = await self.document()
        chart = next(n for n in nodes(document) if self.chart_class in attributes(n).get("class", "").split())
        toolbar = next(n for n in nodes(document) if "companion-actions" in attributes(n).get("class", "").split())
        await self.send("DOM.scrollIntoViewIfNeeded", {"nodeId": chart["nodeId"]})
        top = min((await self.send("DOM.getContentQuads", {"nodeId": chart["nodeId"]}))["quads"][0][1::2])
        bottom = max((await self.send("DOM.getContentQuads", {"nodeId": toolbar["nodeId"]}))["quads"][0][1::2])
        if top < bottom + 12:
            await self.send("Input.dispatchMouseEvent", {"type": "mouseWheel", "x": 400, "y": bottom + 20,
                "deltaX": 0, "deltaY": top - bottom - 12})
            await self.page.wait_for_timeout(100)
        await self.page.screenshot(path=str(path), timeout=5000)

    async def details_open(self):
        panel = next(n for n in nodes(await self.chart()) if attributes(n).get("class") == "ub-details")
        return "open" in attributes(panel)

    async def disclose(self, label):
        # Chromium also exposes a hidden fallback "Details" in the user-agent
        # shadow tree. Only target a summary authored on the disclosure.
        summary = next(
            n for panel in nodes(await self.chart()) if panel.get("nodeName") == "DETAILS"
            for n in panel.get("children", [])
            if n.get("nodeName") == "SUMMARY" and node_text(n) == label
        )
        await self.send("DOM.scrollIntoViewIfNeeded", {"nodeId": summary["nodeId"]})
        quad = (await self.send("DOM.getContentQuads", {"nodeId": summary["nodeId"]}))["quads"][0]
        x, y = sum(quad[::2])/4, sum(quad[1::2])/4
        hit = await self.send("DOM.getNodeForLocation", {"x": round(x), "y": round(y)})
        assert hit["backendNodeId"] in {n.get("backendNodeId") for n in nodes(summary)}
        for event in ("mousePressed", "mouseReleased"):
            await self.send("Input.dispatchMouseEvent", {"type": event, "x": x, "y": y, "button": "left", "clickCount": 1})
        await self.page.wait_for_timeout(100)

    async def keyboard(self, label):
        # CDP DOM focus sets the input origin in the script-disabled OOPIF;
        # real Enter input and a changed rendered state prove activation.
        link = next(n for n in nodes(await self.chart()) if n.get("nodeName") == "A" and node_text(n) == label)
        args = decode(attributes(link)["href"])
        await self.send("DOM.scrollIntoViewIfNeeded", {"nodeId": link["nodeId"]})
        await self.send("DOM.focus", {"nodeId": link["nodeId"]})
        before = await self.state(decode)
        for event in ("keyDown", "keyUp"):
            await self.send("Input.dispatchKeyEvent", {"type": event, "key": "Enter", "code": "Enter", "windowsVirtualKeyCode": 13})
        stop = time.monotonic() + 5
        while time.monotonic() < stop:
            state = await self.state(decode)
            if state and state["state"] != before["state"]:
                assert state["state"] == args["state"]
                return {"label": label, "keyboard": True, "requested": args, "before": before, "rendered": state, "focus_origin": "CDP DOM.focus; real Enter"}
            await self.page.wait_for_timeout(100)
        raise AssertionError("Native Enter did not change the rendered mode")


def synthetic_host_environment(root, home, rpc, rpc_fixture, environ=None):
    source = os.environ if environ is None else environ
    allowed = {key: source[key] for key in ("PATH", "TMPDIR", "LANG", "LC_ALL", "SYSTEMROOT") if key in source}
    return dict(allowed, HOME=str(root / "home"), CODEX_HOME=str(home),
        CODEX_USAGE_DATA_DIR=str(root / "settings"), CODEX_SPEED_ACCEPTANCE_ROOT=str(root),
        CODEX_CLI_PATH=str(rpc), CODEX_BREAKDOWN_RPC_FIXTURE=str(rpc_fixture))


async def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--code", type=Path, default=Path("/Applications/Visual Studio Code.app/Contents/MacOS/Code"))
    parser.add_argument("--output", type=Path, default=Path("output/playwright/usage-breakdown/native"))
    parser.add_argument("--vsix", type=Path, help="Use this exact qualified package, never a fresh rebuild")
    parser.add_argument("--qualification-input", type=Path, help="Hash-bound hosted qualification input")
    args = parser.parse_args()
    repo = Path(__file__).resolve().parents[1]
    args.output.mkdir(parents=True, exist_ok=True)
    diagnostics = {"synthetic_only": True, "stage": "start", "endpoint_attempts": 0}
    diagnostics_path = args.output / "cdp-diagnostics.json"
    with TemporaryDirectory(prefix="speed-native-", dir="/tmp") as raw:
        root = Path(raw).resolve()
        home = root / "codex"
        (root / "home").mkdir()
        now = datetime.now(UTC).replace(microsecond=0)
        breakdown_home(home, now=now)
        (root / "settings").mkdir(mode=0o700)
        atomic_json(root / "settings/settings.json", {
            "schema_version": 1, "codex_home": str(home), "capture_interval_minutes": None,
            "onboarding_complete": True, "timezone": "UTC", "theme": "auto",
            "auto_project_transitions": True, "background_capture": False, "daily_update_checks": False,
        })
        rpc = root / "synthetic-codex"
        shutil.copy2(repo / "scripts/breakdown_rpc_fixture.py", rpc)
        rpc.chmod(0o700)
        rpc_fixture = root / "rpc.json"
        rpc_fixture.write_text(json.dumps({
            "account/read": {"account": {"planType": "pro"}},
            "account/rateLimits/read": {"rateLimitsByLimitId": {"codex": {
                "limitId": "codex", "planType": "pro", "secondary": {"usedPercent": 34,
                "windowDurationMins": 10080, "resetsAt": int((now + timedelta(days=4)).timestamp())},
                "credits": {"balance": "58.000000000000000001", "hasCredits": True, "unlimited": False}}}},
            "account/usage/read": {"summary": {"lifetimeTokens": 0}}}))
        extension = root / "extension"
        package = prepare_extension(repo, extension, args.vsix)
        binary = extension / "bin" / "darwin-arm64" / "codex-usage-agent"
        qualification = json.loads(args.qualification_input.read_text()) if args.qualification_input else None
        user = root / "user-data" / "User"
        user.mkdir(parents=True)
        (user / "settings.json").write_text(json.dumps({"codexUsage.range": "all", "codexUsage.theme": "day",
            "telemetry.telemetryLevel": "off", "update.mode": "none", "extensions.autoUpdate": False,
            "workbench.startupEditor": "none", "window.restoreWindows": "none"}))
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        environment = synthetic_host_environment(root, home, rpc, rpc_fixture)
        with (args.output / "host.log").open("w") as log:
            process = subprocess.Popen(disposable_command(args.code, root, extension, port),
                env=environment, stdout=log, stderr=subprocess.STDOUT, start_new_session=True)
            try:
                deadline = time.monotonic() + 180
                while not (root / "ready.json").exists():
                    if (root / "failure.txt").exists():
                        raise RuntimeError((root / "failure.txt").read_text())
                    if process.poll() is not None or time.monotonic() > deadline:
                        raise TimeoutError("Disposable VS Code host not ready; see host.log")
                    time.sleep(.1)
                async with async_playwright() as playwright:
                    endpoint = wait_cdp_endpoint(port, deadline, diagnostics)
                    browser = await playwright.chromium.connect_over_cdp(endpoint["webSocketDebuggerUrl"], timeout=15000)
                    target, state = await attach_speed_target(browser, deadline, decode, diagnostics, diagnostics_path, BreakdownTarget)
                    (args.output / "initial-state.json").write_text(json.dumps(state, indent=2))
                    assert state["state"]["basis"] == "selected" and state["state"]["grain"] == "daily", state
                    await target.screenshot(args.output / "native-initial.png")
                    hover = await check_native_hover(target, args.output / "native-hover-tab.png")
                    clicks = []
                    async def click(label, predicate=None):
                        diagnostics["stage"] = "rendered click: " + label
                        def matches(uri):
                            return uri.startswith("command:codexUsage.navigateBreakdown?") and predicate(decode(uri)["state"])

                        requested = await target.click(label, decode, match_uri=matches if predicate else None)
                        target.deadline = min(deadline, time.monotonic()+15)
                        rendered = await wait_native_state(target, requested, decode, lambda s, a: s["state"] == a["state"])
                        target.deadline = deadline
                        clicks.append({"label": label, "requested": requested, "rendered": rendered})
                        diagnostics["rendered_clicks"] = clicks
                        diagnostics_path.write_text(json.dumps(diagnostics, indent=2))
                        await target.screenshot(args.output / f"native-{len(clicks)}.png")
                        return rendered
                    for label in ("Tokens", "Project", "Estimated credits", "API cost", "Projects", "Estimated credits", "Tokens", "Other", "Time", "Hourly", "Previous", "Next"):
                        await click(label)
                    await target.disclose("Weekly allowance")
                    await click("Credit balance")
                    await target.disclose("Credit balance")
                    await click("None")
                    await target.disclose("None")
                    await click("Weekly allowance")
                    await click("Daily")
                    assert not await target.details_open()
                    await target.disclose("Details")
                    assert await target.details_open()
                    await target.disclose("Inspect every day")
                    yesterday = (now - timedelta(days=1)).date().isoformat()
                    await click("Yesterday", lambda s: s["detail"] == f"day:{yesterday}")
                    assert await target.details_open()
                    await target.disclose("Inspect every hour occurrence")
                    await click("01:00 UTC", lambda s: s["detail"] == f"hour:{yesterday}T01:00:00+00:00")
                    assert await target.details_open()
                    await click("Projects")
                    await click("project-00", lambda s: s["view"] == "time" and s["project"] == "/synthetic/project-00")
                    clicks.append(await target.keyboard("Daily"))
                    validate_actions(clicks)
                    theme = await theme_journey(target, root, args.output)
                    diagnostics["stage"] = "disconnect"
                    await finish_native_input(root, clicks, target, browser)
                    diagnostics["stage"] = "host evidence"
                while not (root / "host-evidence.json").exists():
                    if (root / "failure.txt").exists():
                        raise RuntimeError((root / "failure.txt").read_text())
                    if time.monotonic() > deadline:
                        raise TimeoutError("Host acceptance did not complete")
                    time.sleep(.1)
                evidence = json.loads((root / "host-evidence.json").read_text())
                evidence["credential_isolation"] = "--use-inmemory-secretstorage; disposable HOME/CODEX_HOME/profile"
                evidence["hover_and_tab"] = hover
                evidence["theme_journey"] = theme
                evidence["binary_sha256"] = hashlib.sha256(binary.read_bytes()).hexdigest()
                evidence["native_target_contract"] = "Explicit OOPIF CDP DOM, hit-tested real input; no injected scripts"
                bind_evidence(evidence, repo, args.code, package, qualification)
                (args.output / "evidence.json").write_text(json.dumps(evidence, indent=2) + "\n")
                diagnostics["stage"] = "complete"
                print(json.dumps({"native_inputs": len(evidence["rendered_input"]), "script_disabled": evidence["script_disabled"]}))
            except (Exception, asyncio.CancelledError) as error:
                diagnostics["failure"] = f"{type(error).__name__}: {error}"
                raise
            finally:
                diagnostics_path.write_text(json.dumps(diagnostics, indent=2) + "\n")
                stop_owned_host(process)


if __name__ == "__main__":
    asyncio.run(main())
