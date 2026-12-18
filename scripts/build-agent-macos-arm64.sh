#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
if [[ "$(uname -s)" != "Darwin" || "$(uname -m)" != "arm64" ]]; then
  echo "This script must run on macOS Apple Silicon." >&2
  exit 2
fi

cd "$repo_root"
exec uv run --locked python scripts/build_native_agent.py darwin-arm64
