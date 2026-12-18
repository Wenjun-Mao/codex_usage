"""Read-only checks of this process's desktop and the two owned listeners."""

import ctypes as c
from ctypes import wintypes as w
import os
import re
import socket
import struct
import sys

from evidence import require


def require_desktop(*, hosted):
    require(sys.platform == "win32" and sys.version_info >= (3, 13)
            and sys.maxsize > 2**32 and os.environ.get("PROCESSOR_ARCHITECTURE") == "AMD64",
            "requires x64 Windows and Python 3.13+")
    kernel = c.WinDLL("kernel32", use_last_error=True)
    user = c.WinDLL("user32", use_last_error=True)
    session = w.DWORD()
    require(kernel.ProcessIdToSessionId(os.getpid(), c.byref(session)), "session query")
    # UOI_IO queries only the current thread's desktop. Never open/switch desktops.
    user.GetThreadDesktop.restype = w.HANDLE
    desktop = user.GetThreadDesktop(kernel.GetCurrentThreadId())
    require(desktop, "missing runner desktop")
    if hosted:
        # The CI runner can own a non-input desktop. Only its own rendered
        # Electron targets receive CDP events, never a logged-in user's desktop.
        require(os.environ.get("GITHUB_ACTIONS") == "true"
                and os.environ.get("RUNNER_OS") == "Windows"
                and os.environ.get("RUNNER_ARCH") == "X64"
                and os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted",
                "expected hosted Windows x64")
        return
    require(session.value != 0, "session zero")
    receiving = w.BOOL()
    require(user.GetUserObjectInformationW(
        w.HANDLE(desktop), 6, c.byref(receiving), c.sizeof(receiving), None
    ), "desktop query")
    require(receiving.value, "no interactive desktop")


def local(parent):
    require(re.fullmatch("[a-zA-Z]:", parent.drive) and parent.is_absolute()
            and parent.resolve(strict=True) == parent, "expected local scratch directory")
    kernel = c.WinDLL("kernel32", use_last_error=True)
    fs = c.create_unicode_buffer(64)
    require(kernel.GetDriveTypeW(parent.anchor) == 3 and kernel.GetVolumeInformationW(
        parent.anchor, None, 0, None, None, None, fs, len(fs)
    ) and fs.value == "NTFS", "requires fixed NTFS scratch volume")


def file_identity(path):
    """Same Windows volume serial and high/low file index as the Rust writer."""
    import msvcrt

    class Info(c.Structure):
        _fields_ = [
            ("attributes", w.DWORD), ("times", w.FILETIME * 3),
            ("volume", w.DWORD), ("size", w.DWORD * 2), ("links", w.DWORD),
            ("high", w.DWORD), ("low", w.DWORD),
        ]

    info = Info()
    with path.open("rb") as file:
        handle = w.HANDLE(msvcrt.get_osfhandle(file.fileno()))
        require(c.WinDLL("kernel32").GetFileInformationByHandle(handle, c.byref(info))
                and info.links == 1, "ledger identity")
    return f"{info.volume}:{info.high}:{info.low}"


def table(family):
    # TCP_TABLE_OWNER_PID_LISTENER; no connections to probe a port, even on failure.
    read = c.WinDLL("iphlpapi").GetExtendedTcpTable
    size = w.DWORD(16_384)
    for _ in range(4):
        require(size.value <= 4 << 20, "oversized listener table")
        buffer = c.create_string_buffer(size.value)
        result = read(buffer, c.byref(size), False, family, 3, 0)
        if result == 0:
            return buffer.raw
        require(result == 122, "listener table query")  # ERROR_INSUFFICIENT_BUFFER
    raise RuntimeError("unstable listener table")


def matching(raw, ipv6, ports, owners):
    # MIB_TCP{,6}ROW_OWNER_PID. Ports are network-order shorts in a DWORD.
    layout = struct.Struct("<16s4x2s26xII" if ipv6 else "<I4s2s10xI")
    count = struct.unpack_from("<I", raw)[0]
    require(4 + count * layout.size <= len(raw), "listener table truncated")
    for row in layout.iter_unpack(raw[4:4 + count * layout.size]):
        if ipv6:
            address, number, state, owner = row
        else:
            state, address, number, owner = row
        port = int.from_bytes(number, "big")
        if owner in owners or port in ports:
            require(state == 2, "not a listener")
            yield owner, address, port


def listeners(ports, owners=()):
    return [
        item
        for family in (socket.AF_INET, socket.AF_INET6)
        for item in matching(table(family), family == socket.AF_INET6, ports, owners)
    ]


def confirm(ports, owners):
    require(len(set(ports)) == len(set(owners)) == 2 and all(
        type(port) is int and 1024 <= port <= 65535 for port in ports
    ), "unexpected ports or owners")
    expected = [(pid, socket.inet_aton("127.0.0.1"), port)
                for pid, port in zip(owners, ports, strict=True)]
    require(sorted(listeners(ports, owners)) == sorted(expected), "listener ownership")
