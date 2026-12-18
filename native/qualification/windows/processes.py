"""Windows-only process containment and sampled working sets for private trials."""

import _winapi
import ctypes as c
import subprocess
import threading
import time
from contextlib import contextmanager
from ctypes import wintypes as w
from pathlib import Path

HANDLE = w.HANDLE
DWORD = w.DWORD
SIZE = c.c_size_t
PTR = c.c_void_p
MAX_PROCESSES = 128
KERNEL = c.WinDLL("kernel32", use_last_error=True)


def api(name, result, *types):
    func = getattr(KERNEL, name)
    func.restype = result
    func.argtypes = types
    return func


def ok(value):
    if not value:
        raise c.WinError(c.get_last_error())
    return value


class Limits(c.Structure):
    _fields_ = [
        ("process_time", c.c_int64),
        ("job_time", c.c_int64),
        ("flags", DWORD),
        ("min_ws", SIZE),
        ("max_ws", SIZE),
        ("count", DWORD),
        ("affinity", SIZE),
        ("priority", DWORD),
        ("scheduling", DWORD),
        ("io", c.c_uint64 * 6),
        ("memory", SIZE * 4),
    ]


class Members(c.Structure):
    _fields_ = [("assigned", DWORD), ("count", DWORD), ("pid", SIZE * MAX_PROCESSES)]


class Memory(c.Structure):
    _fields_ = [
        ("cb", DWORD),
        ("faults", DWORD),
        ("peak_ws", SIZE),
        ("ws", SIZE),
        ("other", SIZE * 6),
    ]


create_job = api("CreateJobObjectW", HANDLE, PTR, w.LPCWSTR)
set_limits = api("SetInformationJobObject", w.BOOL, HANDLE, DWORD, PTR, DWORD)
job_info = api("QueryInformationJobObject", w.BOOL, HANDLE, DWORD, PTR, DWORD, PTR)
assign = api("AssignProcessToJobObject", w.BOOL, HANDLE, HANDLE)
in_job = api("IsProcessInJob", w.BOOL, HANDLE, HANDLE, PTR)
close = api("CloseHandle", w.BOOL, HANDLE)
resume = api("ResumeThread", DWORD, HANDLE)
open_process = api("OpenProcess", HANDLE, DWORD, w.BOOL, DWORD)
image = api("QueryFullProcessImageNameW", w.BOOL, HANDLE, DWORD, w.LPWSTR, PTR)
read_memory = api("K32GetProcessMemoryInfo", w.BOOL, HANDLE, PTR, DWORD)
terminate_job = api("TerminateJobObject", w.BOOL, HANDLE, DWORD)


@contextmanager
def private_job():
    # JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, a new unnamed job per invocation.
    limits = Limits(flags=0x2000)
    job = ok(create_job(None, None))
    try:
        ok(set_limits(job, 9, c.byref(limits), c.sizeof(limits)))
        yield job
    finally:
        ok(close(job))


def pids(job):
    roster = Members()
    ok(job_info(job, 3, c.byref(roster), c.sizeof(roster), None))
    if roster.count != roster.assigned or roster.count > MAX_PROCESSES:
        raise RuntimeError("incomplete process roster")
    return roster.pid[: roster.count]


@contextmanager
def member(job, pid):
    # Only open a PID from this trial's job. Recheck after opening for reuse.
    if pid not in pids(job):
        raise ProcessLookupError
    handle = open_process(0x1000, False, pid)
    if not handle:
        if pid not in pids(job):
            raise ProcessLookupError
        raise c.WinError(c.get_last_error())
    try:
        belongs = w.BOOL()
        ok(in_job(handle, job, c.byref(belongs)))
        if not belongs.value:
            raise ProcessLookupError
        yield handle
    finally:
        ok(close(handle))


def executable(job, pid):
    name = c.create_unicode_buffer(32768)
    size = DWORD(len(name))
    with member(job, pid) as handle:
        ok(image(handle, 0, name, c.byref(size)))
    return Path(name.value)


class Sampler:
    """Total working set across a job; shared pages can count more than once."""

    def __init__(self, job):
        self.job = job
        self.samples = []
        self.stop = threading.Event()
        self.error = None
        self.worker = threading.Thread(target=self.run, daemon=True)

    def sample(self):
        group = pids(self.job)
        total = 0
        for pid in group:
            try:
                with member(self.job, pid) as handle:
                    info = Memory(cb=c.sizeof(Memory))
                    if not read_memory(handle, c.byref(info), info.cb):
                        if pid not in pids(self.job):
                            continue
                        raise c.WinError(c.get_last_error())
                    total += info.ws
            except ProcessLookupError:
                continue
        if total:
            self.samples.append((time.perf_counter(), total, len(group)))

    def run(self):
        try:
            while not self.stop.is_set():
                self.sample()
                self.stop.wait(0.025)
        except Exception as exc:
            self.error = exc

    def finish(self, start, end):
        self.stop.set()
        self.worker.join(timeout=5)
        if self.worker.is_alive() or self.error:
            raise RuntimeError("working-set sampling failed") from self.error
        points = [(t, b) for t, b, _ in self.samples if start <= t <= end]
        if len(points) < 2:
            raise RuntimeError("insufficient memory samples")
        # Extend the end samples to cover the sub-interval between polls.
        points.insert(0, (start, points[0][1]))
        points.append((end, points[-1][1]))
        area = sum(
            (t2 - t1) * (v1 + v2) / 2 for (t1, v1), (t2, v2) in zip(points, points[1:])
        )
        return {
            "sample_count": len(points) - 2,
            "max_gap_ms": round(
                max(b[0] - a[0] for a, b in zip(points, points[1:])) * 1000, 2
            ),
            "peak_bytes": max(v for _, v in points),
            "mean_bytes": round(area / (end - start)),
            "max_processes": max(n for _, _, n in self.samples),
        }


class Trial:
    def __init__(self, job, process, pid, start):
        self.job = job
        self.handle = process
        self.pid = pid
        self.start = start
        self.memory = Sampler(job)

    def exit_code(self):
        if _winapi.WaitForSingleObject(self.handle, 0) == _winapi.WAIT_TIMEOUT:
            return None
        return _winapi.GetExitCodeProcess(self.handle)

    def retired(self):
        return self.exit_code() is not None and not pids(self.job)

    def wait(self, timeout=45):
        stop = time.monotonic() + timeout
        while not self.retired():
            if time.monotonic() > stop:
                raise TimeoutError("collector process group")
            time.sleep(0.025)
        return self.exit_code()


@contextmanager
def launch(exe, args, profile):
    if not exe.is_absolute() or not exe.is_file():
        raise ValueError("expected a pinned local executable")
    with private_job() as job:
        # As in subprocess.Popen, except retain the initial thread handle.
        # No one-file bootloader or worker may execute before job assignment.
        start = time.perf_counter()
        process, thread, pid, _ = _winapi.CreateProcess(
            str(exe),
            subprocess.list2cmdline([str(exe), *args]),
            None,
            None,
            False,
            subprocess.CREATE_NO_WINDOW | 0x4,  # CREATE_SUSPENDED
            profile.env,
            str(profile.root),
            subprocess.STARTUPINFO(),
        )
        trial = Trial(job, process, pid, start)
        assigned = False
        try:
            ok(assign(job, process))
            assigned = True
            if executable(job, pid) != exe:
                raise RuntimeError("unexpected launcher image")
            if resume(thread) != 1:
                raise RuntimeError("primary thread was not suspended exactly once")
            trial.memory.worker.start()
            yield trial
        finally:
            trial.memory.stop.set()
            if trial.memory.worker.ident is not None:
                trial.memory.worker.join(timeout=5)
            try:
                if not assigned:
                    _winapi.TerminateProcess(process, 1)
                    _winapi.WaitForSingleObject(process, 10000)
                elif not trial.retired():
                    ok(terminate_job(job, 1))
                    trial.wait(timeout=10)
            finally:
                _winapi.CloseHandle(thread)
                _winapi.CloseHandle(process)
