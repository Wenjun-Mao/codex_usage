"""JSON adapter for invoking offline release-tool APIs from node:test."""
import ast
import json
from pathlib import Path
import sys
import tomllib

ROOT = Path(__file__).resolve().parents[4]
sys.path[:0] = [str(Path(__file__).parent), str(ROOT / "scripts"), str(ROOT / "src")]


def versions():
    def read(path):
        return tomllib.loads((ROOT / path).read_text(encoding="utf-8"))

    project = read("pyproject.toml")["project"]
    tools = read("uv.lock")["package"]
    manifest = read("native/Cargo.toml")
    cargo = read("native/Cargo.lock")["package"]
    tree = ast.parse((ROOT / "src/codex_usage/__init__.py").read_bytes())
    return dict(project=project, tools=[p["version"] for p in tools if p["name"] == project["name"]],
                legacy=[ast.literal_eval(n.value) for n in tree.body if isinstance(n, ast.Assign)
                        and getattr(n.targets[0], "id", None) == "__version__"],
                native=manifest["workspace"]["package"]["version"],
                crates={p["name"]: p["version"] for p in cargo if "source" not in p},
                packages=[p["name"] for p in tools])


def main(name, requests):
    if name == "versions":
        return versions()
    if name == "payload":
        from payloads import payloads
        return payloads(requests[0], requests[1:])
    if name in ("promotion", "journal", "desktop", "coordinator", "bundle", "assurance"):
        import sqlite3
        if name == "assurance":
            from assurance import check as fn
        elif name == "desktop":
            from desktop import desktop as fn
        elif name == "bundle":
            from bundles import bundle as fn
        elif name == "coordinator":
            from operations import coordinator as fn
        else:
            from promotion import promotion, journal
            fn = {"promotion": promotion, "journal": journal}[name]
        results = []
        for request in requests:
            try:
                results.append(fn(request))
            except (ValueError, sqlite3.OperationalError) as exc:
                results.append({"rejected": str(exc)})
        return results
    raise ValueError(f"Unknown release-tool adapter: {name}")


if __name__ == "__main__":
    print(json.dumps(main(sys.argv[1], json.load(sys.stdin))))
