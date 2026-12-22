"""Compare how a VM run and its linked program meet host signals and closed output pipes on Linux."""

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


CLOSING = """import std.io

resource Held {
    name: String
}

fn close(held: Held) uses io {
    match held {
        Held(name: name) => KEPT("{name} closes\\n")
    }
}

fn main() uses io {
    let handled = supervise { LOST("lost\\n") }
    KEPT("supervised {handled.is_err()}\\n")
    let held = Held(name: "the resource")
    for _ in 0..5000 {
        LOST("a line nobody reads\\n")
    }
    close(held)
}
"""


def closed_pipe(wzi, lost, kept, statement):
    with tempfile.TemporaryDirectory() as temp:
        source = CLOSING.replace("LOST", statement[lost]).replace("KEPT", statement[kept])
        Path(temp, "closing.wzi").write_text(source)
        subprocess.run([wzi, "build", "closing.wzi", "--output", "linked"], cwd=temp, check=True)
        for argv in ([wzi, "run", "closing.wzi"], ["./linked"]):
            reader, writer = os.pipe()
            os.close(reader)
            try:
                ran = subprocess.run(argv, cwd=temp, stdin=subprocess.DEVNULL, timeout=60,
                                     **{lost: writer, kept: subprocess.PIPE})
            finally:
                os.close(writer)
            outcome = ran.returncode, getattr(ran, kept)
            if outcome != (141, b"supervised true\nthe resource closes\n"):
                raise RuntimeError(f"{argv} with {lost} closed: {outcome!r}")
        print(f"closed {lost}: VM and executable end with 141 after the program's cleanup and no message")


if __name__ == "__main__":
    compiler = Path(sys.argv[1]).resolve(strict=True)
    compare(compiler, FIXTURES / "signal_interrupt.wzi", signal.SIGINT, 130, READY, b"")
    compare(compiler, FIXTURES / "signal_terminate.wzi", signal.SIGTERM, 1, READY, b"cancelled")
    compare(compiler, FIXTURES / "signal_interrupt_during_close.wzi", signal.SIGINT,
            130, READY + b"close resumes\n", b"suppressed exit(9)")
    statement = {"stdout": "io.write", "stderr": "io.eprint"}
    closed_pipe(compiler, "stdout", "stderr", statement)
    closed_pipe(compiler, "stderr", "stdout", statement)
