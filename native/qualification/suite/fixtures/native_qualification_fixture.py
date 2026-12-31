"""Complete synthetic native evidence bound to an existing hosted proof."""
from hashlib import sha256

from qualification_fixture import policy
from importlib import import_module as load_tool

native = load_tool("release.native")


def actions():
    """Independent synthetic editor trace across a calendar boundary."""
    rows = [
        ("Tokens", "daily tokens model weekly"),
        ("Project", "daily tokens project weekly"),
        ("Estimated credits", "daily credits project weekly"),
        ("API cost", "daily cost project weekly"),
        ("Projects", "daily cost project weekly"),
        ("Estimated credits", "daily credits project weekly"),
        ("Tokens", "daily tokens project weekly"),
        ("Other", "daily tokens project weekly"),
        ("Time", "daily tokens project weekly"),
        ("Hourly", "hourly tokens project weekly"),
        ("Previous", "hourly tokens project weekly"),
        ("Next", "hourly tokens project weekly"),
        ("Credit balance", "hourly tokens project balance"),
        ("None", "hourly tokens project none"),
        ("Weekly allowance", "hourly tokens project weekly"),
        ("Daily", "daily tokens project weekly"),
        ("Yesterday", "hourly tokens project weekly"),
        ("01:00 UTC", "hourly tokens project weekly"),
        ("Projects", "hourly tokens project weekly"),
        ("project-00", "hourly tokens project weekly"),
        ("Daily", "daily tokens project weekly"),
    ]
    steps = []
    for index, (label, values) in enumerate(rows):
        day = "2026-12-25" if index == 10 else "2027-01-01" if index < 16 else "2026-12-31"
        grain, metric, group, overlay = values.split()
        detail = {7: "other", 8: "other", 16: "day:2026-12-31",
                  17: "hour:2026-12-31T01:00:00+00:00", 18: "hour:2026-12-31T01:00:00+00:00"}
        state = dict(basis="selected", grain=grain, metric=metric, group=group,
                     overlay=overlay, day=day, detail=detail.get(index, ""),
                     project="/synthetic/project-00" if index >= 19 else "",
                     view="project" if index in (4, 5, 6, 7, 18) else "time")
        steps.append({"label": label, "requested": {"state": state, "scope": f"{index:064x}"},
                      "rendered": {"state": state, "scope": f"{index + 1:064x}"}})
    steps[-1].update(keyboard=True, before=steps[-2]["rendered"])
    return steps


def native_evidence(hosted, manifest, package):
    inputs = actions()
    theme_state = {"scope": "a"*64, "state": {"metric": "tokens"}}
    initial_speed = {"granularity": "hourly", "window_start": "2026-10-01"}
    initial_allowance = {"scope": "a"*64, "accepted_scope": "a"*64, "state": {"kind": "periods", "index": 0}, "inspection_visible": True,
        "has_observations": True, "inspection_sha256": "f"*64}
    changed_allowance = dict(initial_allowance, scope="b"*64, accepted_scope="b"*64, state={"kind": "periods", "index": 1}, inspection_sha256="e"*64)
    theme = {"initial_speed": initial_speed, "initial_allowance": initial_allowance, "script_disabled": True, "initial_state": theme_state, "updates": [],
        'deferred_history': dict(unrequested_reports=24, unrequested_scope='d'*64,
            updates=[dict(theme=t, scope='d'*64, deferred=True, screenshot='unrequested.png') for t in ('night','day')],
            requested=dict(scope='d'*64, state={'kind':''}), rendered_state={'kind':''},
            response_scope='e'*64, rendered_scope='e'*64, current_before='f'*64, current_after='f'*64,
            history_visible=True, issued_origin_verified=True, seconds=.1, screenshot='loaded.png'),
        "breakdown": {"before": {"state": {"metric": "cost"}}, "requested": theme_state, "rendered": theme_state},
        "allowance": {"requested": {"scope": "a"*64, "state": changed_allowance["state"]}, "rendered": changed_allowance},
        "speed": {"requested": {"granularity": "daily"}, "rendered": {"granularity": "daily"}},
        "action_screenshot": "theme-actions.png"}
    for serial, (name, editor, color) in enumerate([
        ("night", None, "rgb(16, 19, 22)"), ("day", None, "rgb(245, 247, 249)"),
        ("auto", "Default Dark Modern", "rgb(31, 31, 31)"),
        ("auto", "Default Light Modern", "rgb(245, 247, 249)"), ("night", None, "rgb(16, 19, 22)")], 1):
        theme["updates"].append({"serial": serial, "theme": name, "editor_theme": editor,
            "background": color, "color": "rgb(237, 242, 245)" if name == "night" else "rgb(204, 204, 204)" if editor == "Default Dark Modern" else "rgb(23, 32, 39)", "complete_content": True,
            "configuration_persisted": True, "breakdown": theme_state, "speed": initial_speed, "allowance": initial_allowance, "screenshot": "theme.png", "seconds": .1})
    return {"theme_journey": theme, "synthetic_only": True, "script_disabled": True, "strict_host_validation": True,
        "no_capture_command": True, "no_scripts_or_csp_relaxation": True, "rendered_input": inputs,
        "qualified_package": package, "binary_sha256": package["collector_sha256"],
        "qualification_input": {"hosted": {"receipt_id": hosted["receipt_id"], "receipt_digest": hosted["receipt_digest"],
            "manifest_sha256": policy.fingerprint(manifest)}, "package": package},
        "native_host": {"version": policy.HOST["version"], "commit": policy.HOST["commit"],
            "executable_sha256": "e"*64}, "native_vscode": policy.HOST["version"],
        "harness": {"metadata_patch": native.PATCH,
            "acceptance_sha256": sha256((policy.ROOT / native.HARNESS).read_bytes()).hexdigest()},
        "credential_isolation": "--use-inmemory-secretstorage; disposable HOME/CODEX_HOME/profile",
        "hover_and_tab": {"hover_within_250ms": True, "script_disabled": True, "numeric_format_readable": True,
            "native_title_inheritance_suppressed": True, "hover_seconds": [.025, .03],
            "tab_traversal": "CDP focus origin; real Tab reaches next usage bar"}}
