"""Probe the native host file channel during creation, replacement and failure."""
import json
from pathlib import Path
import subprocess

import pytest


@pytest.mark.parametrize("exists", [False, True])
@pytest.mark.parametrize("fault", ["ok", "write", "rename"])
def test_theme_handoff_publishes_only_a_complete_record(tmp_path, exists, fault):
    assigned = tmp_path / "theme-assigned.json"
    old = None
    if exists:
        old = json.dumps({"phase": "unrequested", "serial": 1, "theme": "day"})
        assigned.write_text(old)
    fixture = Path(__file__).with_name("native_signal_fixture.cjs").resolve()
    result = subprocess.run(
        ["node", str(fixture), str(tmp_path), fault],
        cwd=fixture.parents[1], check=True, stdout=subprocess.PIPE, text=True, timeout=10,
    )
    assert json.loads(result.stdout) == [old, old]
    assert not list(tmp_path.glob("theme-assigned.json.*"))
    if fault == "ok":
        data = json.loads(assigned.read_text())
        assert (data["phase"], data["serial"], data["theme"]) == ("loaded", 1, "night")
    else:
        assert (assigned.read_text() if assigned.exists() else None) == old
        assert f"injected {fault} failure" in (tmp_path / "failure.txt").read_text()
