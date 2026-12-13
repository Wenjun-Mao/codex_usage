#!/usr/bin/env bash
# Shared private-runtime preparation for both native macOS package entrypoints.
# The hosted qualification step admits its prepared dependency runtime.
# Local saved builds are validated by build_sqlite_runtime.py before use.

macos_package_uv() {
  UV_PROJECT_ENVIRONMENT="$macos_package_environment" uv "$@"
}

prepare_macos_package_runtime() {
  local repository="$1"
  local runtime_root="$repository/build/sqlite-runtime-macos-arm64-py31316"
  local tool
  for tool in uv cc make ar perl; do
    if ! command -v "$tool" >/dev/null 2>&1; then
      echo "Native runtime preparation requires installed tool: $tool" >&2
      return 1
    fi
  done
  if [[ "${GITHUB_ACTIONS-}" == "true" && "${CODEX_USAGE_QUALIFICATION_RUNTIME-}" == "1" ]]; then
    runtime_root="$repository/build/sqlite-runtime-qualified"
    if [[ -L "$runtime_root" || -L "$runtime_root/install" || ! -x "$runtime_root/install/bin/python3.13" ]]; then
      echo "Missing prepared qualification runtime: $runtime_root" >&2
      return 1
    fi
  elif [[ -f "$repository/build/sqlite-runtime-verified/manifest.json" ]]; then
    runtime_root="$repository/build/sqlite-runtime-verified"
  fi
  macos_package_environment="$repository/build/package-venv-macos-arm64"
  if [[ -L "$macos_package_environment" ]]; then
    echo "Private package environment must not be a symlink: $macos_package_environment" >&2
    return 1
  fi
  # qualification-tools provides Python 3.13 and uv, not a project environment.
  # Installed `uv help run`: --no-project skips project discovery; --isolated
  # also avoids a discovered/active .venv. No project sync or Python download.
  if [[ "$runtime_root" != "$repository/build/sqlite-runtime-qualified" ]]; then
    uv run --isolated --no-project --no-python-downloads --python 3.13 python \
      "$repository/scripts/build_sqlite_runtime.py" --output "$runtime_root" || return
  fi
  macos_package_uv sync --locked --python "$runtime_root/install/bin/python3.13" \
    --group package || return
  # Fail if uv reused an environment based on a different same-version Python.
  macos_package_uv run --no-sync python -I -B -c \
    'import pathlib, platform, sys; assert sys.platform == "darwin" and platform.machine() == "arm64"; assert sys.version_info[:3] == (3, 13, 16), sys.version; assert pathlib.Path(sys.base_prefix).resolve() == pathlib.Path(sys.argv[1]).resolve(), sys.base_prefix' \
    "$runtime_root/install" || return
  macos_package_uv run --no-sync python "$repository/scripts/check_sqlite_runtime.py"
}
