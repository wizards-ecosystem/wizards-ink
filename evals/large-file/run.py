"""Runs evals/large-file/main.wzi on inputs of growing size and records peak memory.

The program holds one chunk at a time, so peak memory must stay flat while the input
grows. Each run is checked byte for byte against an independent computation of the
transform, and the final check compares the largest peak with the smallest.

    python evals/large-file/run.py --wzi target/release/wzi --mebibytes 4 --growth 4
"""

from __future__ import annotations

import argparse
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent
PROGRAM = Path(__file__).resolve().parent / "main.wzi"


def write_input(path: Path, size: int) -> None:
    block = bytes((index * 7 + 3) % 256 for index in range(4099))
    with path.open("wb") as file:
        for start in range(0, size, len(block)):
            file.write(block[: size - start])


def expected(data: bytes) -> tuple[bytes, int]:
    shifted = bytes((byte + 13) % 256 for byte in data)
    state = 0x811C9DC5
    for byte in shifted:
        state = ((state ^ byte) * 0x01000193) & 0xFFFFFFFF
    return shifted, state


def peak_bytes(process: subprocess.Popen) -> int:
    if sys.platform == "win32":
        import ctypes
        from ctypes import wintypes

        class Counters(ctypes.Structure):
            _fields_ = [
                ("cb", wintypes.DWORD),
                ("PageFaultCount", wintypes.DWORD),
                ("PeakWorkingSetSize", ctypes.c_size_t),
                ("WorkingSetSize", ctypes.c_size_t),
                ("QuotaPeakPagedPoolUsage", ctypes.c_size_t),
                ("QuotaPagedPoolUsage", ctypes.c_size_t),
                ("QuotaPeakNonPagedPoolUsage", ctypes.c_size_t),
                ("QuotaNonPagedPoolUsage", ctypes.c_size_t),
                ("PagefileUsage", ctypes.c_size_t),
                ("PeakPagefileUsage", ctypes.c_size_t),
            ]

        counters = Counters()
        counters.cb = ctypes.sizeof(counters)
        handle = ctypes.windll.kernel32.OpenProcess(0x1000 | 0x0400, False, process.pid)
        peak = 0
        while process.poll() is None:
            if ctypes.windll.psapi.GetProcessMemoryInfo(
                handle, ctypes.byref(counters), counters.cb
            ):
                peak = max(peak, counters.PeakWorkingSetSize)
            time.sleep(0.02)
        ctypes.windll.kernel32.CloseHandle(handle)
        return peak
    import os

    _, status, usage = os.wait4(process.pid, 0)
    process.returncode = os.waitstatus_to_exitcode(status)
    return usage.ru_maxrss * 1024


def run(wzi: Path, size: int) -> tuple[int, float]:
    with tempfile.TemporaryDirectory() as work:
        folder = Path(work)
        # A child's peak on Linux is at least its parent's size when it starts, so the input is not held here.
        write_input(folder / "input.bin", size)
        started = time.monotonic()
        process = subprocess.Popen(
            [
                str(wzi), "run", str(PROGRAM), "--allow", "fs", "--allow", "io",
                "--allow", "env", "--", str(folder),
            ],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        peak = peak_bytes(process)
        out, err = process.communicate()
        if process.returncode != 0:
            raise SystemExit(f"{size} bytes: the program failed\n{err.decode()}")
        shifted, hash_ = expected((folder / "input.bin").read_bytes())
        if (folder / "output.bin").read_bytes() != shifted:
            raise SystemExit(f"{size} bytes: output.bin is not the shifted input")
        want = f"{size} bytes, fnv1a {hash_}"
        if out.decode().strip() != want:
            raise SystemExit(f"{size} bytes: printed {out.decode()!r}, wanted {want!r}")
        return peak, time.monotonic() - started


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--wzi", type=Path, default=ROOT / "target/release/wzi")
    parser.add_argument("--mebibytes", type=int, default=4)
    parser.add_argument("--growth", type=int, default=4)
    parser.add_argument("--slack-mebibytes", type=int, default=8)
    arguments = parser.parse_args()
    small = arguments.mebibytes * 1024 * 1024
    large = small * arguments.growth
    results = {}
    for size in (small, large):
        peak, seconds = run(arguments.wzi, size)
        results[size] = peak
        print(f"{size:>12} bytes: peak {peak / 1048576:8.1f} MiB in {seconds:6.1f} s")
    allowed = results[small] * 1.25 + arguments.slack_mebibytes * 1048576
    if results[large] > allowed:
        raise SystemExit(
            f"peak memory grew with the input: {results[small]} -> {results[large]} bytes"
        )
    print("peak memory is flat")


if __name__ == "__main__":
    main()
