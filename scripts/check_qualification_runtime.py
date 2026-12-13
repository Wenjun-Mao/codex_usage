"""Probe native Python and a disposable, offline venv before qualification reuse."""
from importlib import import_module
from pathlib import Path
import ssl
import subprocess
import sys
import sysconfig
import venv


COMMON_MODULES = ("_bz2", "_ctypes", "_hashlib", "_multiprocessing", "_posixsubprocess",
    "_sqlite3", "_ssl", "ctypes.util", "fcntl", "mmap", "pyexpat", "select", "zlib")
PLATFORM_MODULES = {"linux": ("_posixshmem", "resource"), "darwin": ("_scproxy",)}


def check_modules(prefix):
    for name in (*COMMON_MODULES, *PLATFORM_MODULES[sys.platform]):
        print(f"probe: {name}", flush=True)
        module = import_module(name)
        origin = module.__spec__.origin
        if origin in ("built-in", "frozen") and name not in ("_sqlite3", "_ssl"):
            continue
        if not origin or not Path(origin).resolve().is_relative_to(prefix):
            raise RuntimeError(f"{name} loaded outside the private runtime")


def check(prefix, python, openssl, source, environment):
    print("probe: python-abi", flush=True)
    if (Path(sys.base_prefix).resolve() != prefix or ".".join(map(str, sys.version_info[:3])) != python
            or not sysconfig.get_config_var("Py_ENABLE_SHARED") or sysconfig.get_config_var("Py_GIL_DISABLED")):
        raise RuntimeError("Unexpected private Python identity or ABI")
    library = prefix / "lib" / sysconfig.get_config_var("LDLIBRARY")
    if not library.resolve().is_relative_to(prefix) or not library.is_file():
        raise RuntimeError("Missing private Python shared library")
    check_modules(prefix)
    print("probe: openssl", flush=True)
    if ssl.OPENSSL_VERSION.split()[1] != openssl or ssl.create_default_context().verify_mode != ssl.CERT_REQUIRED:
        raise RuntimeError("Unexpected private OpenSSL identity or TLS configuration")

    print("probe: sqlite", flush=True)
    sys.path.insert(0, source)
    from codex_usage.sqlite_runtime import require_release_runtime
    require_release_runtime()

    # Exercise interpreter discovery and launch without installing packages,
    # invoking uv's locked sync, or connecting to a package index.
    print("probe: offline-venv", flush=True)
    venv.EnvBuilder(with_pip=False, symlinks=True).create(environment)
    subprocess.run([str(Path(environment) / "bin/python"), "-I", "-B", "-c",
        "import pathlib, sys; assert pathlib.Path(sys.base_prefix).resolve() == pathlib.Path(sys.argv[1]); "
        "assert sys.prefix != sys.base_prefix", str(prefix)], check=True, timeout=10)


if __name__ == "__main__":
    prefix, python, openssl, source, environment = sys.argv[1:]
    check(Path(prefix), python, openssl, source, environment)
