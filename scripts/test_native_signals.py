"""Compare VM and linked-program delivery of real host signals on Linux."""

import os
from pathlib import Path
import select
import signal
import subprocess
import sys
import tempfile
import time


FIXTURES = Path(__file__).resolve().parents[1] / "crates/wizc/tests/fixtures/host"
READY = b"waiting\n"


def run(directory, argv, which):
    with subprocess.Popen(argv, cwd=directory, env={}, stdin=subprocess.DEVNULL,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE) as child:
        try:
            marker = b""
            deadline = time.monotonic() + 30
            while len(marker) < len(READY):
                remaining = max(0, deadline - time.monotonic())
                if not select.select([child.stdout], [], [], remaining)[0]:
                    raise TimeoutError(f"{argv}: no readiness marker")
                part = os.read(child.stdout.fileno(), len(READY) - len(marker))
                if not part:
                    break
                marker += part
            if marker != READY:
                raise RuntimeError(f"{argv}: expected {READY!r}, got {marker!r}")
            child.send_signal(which)
            out, err = child.communicate(timeout=15)
        finally:
            if child.poll() is None:
                child.kill()
                child.communicate()
        return child.returncode, marker + out, err


def compare(wzi, fixture, which, code, expected, failure):
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp)
        source = root / fixture.name
        source.write_text(fixture.read_text().replace('"ROOT"', '"."'))
        executable = root / "linked"
        subprocess.run([wzi, "build", source.name, "--output", executable], cwd=root, check=True)
        reference = run(root, [wzi, "run", source.name], which)
        if reference[:2] != (code, expected) or failure not in reference[2]:
            raise RuntimeError(f"{fixture.name}: unexpected VM outcome {reference!r}")
        isolated = root / "isolated"
        isolated.mkdir()
        actual = run(isolated, [executable], which)
        if actual != reference:
            raise RuntimeError(f"{fixture.name}: standalone {actual!r}, VM {reference!r}")
        print(f"{fixture.name}: VM and executable agree on exit {code}, stdout and stderr")


if __name__ == "__main__":
    compiler = Path(sys.argv[1]).resolve(strict=True)
    compare(compiler, FIXTURES / "signal_interrupt.wzi", signal.SIGINT, 130, READY, b"")
    compare(compiler, FIXTURES / "signal_terminate.wzi", signal.SIGTERM, 1, READY, b"cancelled")
    compare(compiler, FIXTURES / "signal_interrupt_during_close.wzi", signal.SIGINT,
            130, READY + b"close resumes\n", b"suppressed exit(9)")
