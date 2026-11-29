"""Run the nightly tier unattended and retain its evidence (ADR-0148).

Runs every nightly job at the clean HEAD, one after another, each command under a
deadline, and writes `<out>/<revision>/manifest.json`: the revision, host, toolchain,
each command's exit and time, and the SHA-256 of every retained file. A job's own reports
are deleted before it runs and copied beside its logs after; build trees are not.
A revision that already passed is not run again. A milestone record cites the
manifest. `JOBS` is the one definition of the tier: the nightly jobs in
`.github/workflows/ci.yml` install the tools and run `--job <name>`.

Linux only (the fuzz and memory gates need it). On Windows, run it inside WSL as a
detached process so the session that launched it can end.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import platform
import shutil
import signal
import subprocess
import sys
import time
from datetime import datetime, timezone
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PY = sys.executable
DEFAULT_OUT = Path.home() / "wizzy-nightly"
DEFAULT_TIMEOUT_HOURS = 4.0

Command = tuple[str, ...]

# The sanitizer and Miri jobs need nightly features; the channel is pinned by date so a manifest
# names the compiler that produced it, and moving it is a change of its own.
NIGHTLY = "+nightly-2026-09-01"

# Miri runs only the unit tests that call the native tier's helpers and views directly, which
# reach no compiled code, foreign call or host I/O, under Stacked and then Tree Borrows.
MIRI_TESTS: Command = ("native::state::tests::",)
MIRI_TEST: Command = ("cargo", NIGHTLY, "miri", "test", "-p", "wizc", "--lib", "--locked", "--")

# The native tier places its stack floor by a local's address, which the sanitizer's fake
# stack for use-after-return would move off the thread's stack, so that check is off.
# `wizzy_asan` poisons the heap's pooled blocks, the manual poisoning AddressSanitizer
# documents for a pooling allocator (Serebryany et al., USENIX ATC 2012).
# The soak sweeps the corpus under engine settings that must not change a program (Csmith,
# PLDI 2011; wasmtime's differential fuzzing), under PCT schedules (Burckhardt et al.,
# ASPLOS 2010), with unreached statements deleted (EMI, Le et al., PLDI 2014) and with rule
# violations written in (Hephaestus, Chaliasos et al., PLDI 2022).
JOBS: dict[str, tuple[Command, ...]] = {
    "compiler-memory": ((PY, "scripts/compiler_memory_gate.py"),),
    "fuzz": ((PY, "scripts/fuzz_matrix.py"),),
    "asan": (
        (
            "env", "RUSTFLAGS=-Zsanitizer=address --cfg wizzy_asan",
            "ASAN_OPTIONS=detect_leaks=1:detect_stack_use_after_return=0",
            "cargo", NIGHTLY, "test", "-Zbuild-std", "--target", "x86_64-unknown-linux-gnu",
            "-p", "wizc", "--test", "corpus", "--test", "differential", "--locked",
        ),
    ),
    "miri": (
        ("cargo", NIGHTLY, "miri", "setup"),
        (*MIRI_TEST, *MIRI_TESTS),
        ("env", "MIRIFLAGS=-Zmiri-tree-borrows", *MIRI_TEST, *MIRI_TESTS),
    ),
    "soak": (
        ("cargo", "test", "--release", "--locked", "--", "--ignored", "--nocapture"),
    ),
}

RETAIN: dict[str, tuple[str, tuple[str, ...]]] = {
    "compiler-memory": ("target/compiler-memory-gate", ("*.json",)),
    "fuzz": (
        "target/fuzz-matrix",
        (
            "execution.json",
            "targets/*/afl-output/default/fuzzer_stats",
            "targets/*/afl-output/default/crashes/id*",
            "targets/*/afl-output/default/hangs/id*",
        ),
    ),
}


class NightlyError(Exception):
    """The run cannot bind its evidence to a revision."""


def git(root: Path, *args: str) -> str:
    done = subprocess.run(["git", *args], cwd=root, capture_output=True, text=True)
    if done.returncode != 0:
        raise NightlyError(f"git {' '.join(args)}: {done.stderr.strip()}")
    return done.stdout.strip()


def clean_head(root: Path) -> str:
    if git(root, "status", "--porcelain"):
        raise NightlyError("the working tree is not clean; evidence must bind one revision")
    return git(root, "rev-parse", "HEAD")


def version(argv: tuple[str, ...]) -> str:
    try:
        done = subprocess.run(argv, capture_output=True, text=True, timeout=60)
    except (OSError, subprocess.SubprocessError) as error:
        return f"unavailable: {error}"
    return (done.stdout or done.stderr).strip()


def run_command(argv: Command, root: Path, log: Path, timeout: float) -> str | int:
    """The exit code, or "timeout" after the whole process group is killed."""
    resolved = shutil.which(argv[0]) or argv[0]
    with open(log, "wb") as out:
        child = subprocess.Popen(
            [resolved, *argv[1:]],
            cwd=root,
            stdin=subprocess.DEVNULL,
            stdout=out,
            stderr=subprocess.STDOUT,
            start_new_session=os.name == "posix",
        )
        try:
            return child.wait(timeout=timeout)
        except subprocess.TimeoutExpired:
            kill(child)
            return "timeout"
        except BaseException:
            kill(child)
            raise


def kill(child: subprocess.Popen) -> None:
    if os.name == "posix":
        try:
            os.killpg(child.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
    else:
        child.kill()
    child.wait()


def retained(root: Path, job: str) -> list[Path]:
    """The files of a job's reports that exist now under its source directory."""
    if job not in RETAIN:
        return []
    source, patterns = RETAIN[job]
    base = root / source
    return [
        path for pattern in patterns for path in sorted(base.glob(pattern)) if path.is_file()
    ]


def discard_reports(root: Path, job: str) -> None:
    """Deletes a job's reports before it runs, so a run that fails before writing
    them retains none from an earlier run."""
    for path in retained(root, job):
        path.unlink()


def retain(root: Path, job: str, out: Path) -> None:
    if job not in RETAIN:
        return
    base = root / RETAIN[job][0]
    for path in retained(root, job):
        target = out / job / path.relative_to(base)
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(path, target)


def digests(out: Path) -> dict[str, str]:
    return {
        path.relative_to(out).as_posix(): hashlib.sha256(path.read_bytes()).hexdigest()
        for path in sorted(out.rglob("*"))
        if path.is_file() and path.name != "manifest.json"
    }


def write_manifest(out: Path, manifest: dict) -> None:
    manifest["files"] = digests(out)
    with open(out / "manifest.json", "w", encoding="utf-8", newline="\n") as file:
        file.write(json.dumps(manifest, indent=2, sort_keys=True) + "\n")


def run_nightly(
    root: Path,
    out_base: Path,
    *,
    jobs: dict[str, tuple[Command, ...]] = JOBS,
    timeout: float = DEFAULT_TIMEOUT_HOURS * 3600,
    force: bool = False,
) -> int:
    revision = clean_head(root)
    label = revision if set(jobs) == set(JOBS) else f"{revision}-{'+'.join(jobs)}"
    out = out_base / label
    previous = out / "manifest.json"
    if previous.exists() and not force:
        if json.loads(previous.read_text(encoding="utf-8")).get("status") == "pass":
            print(f"nightly: {revision} already passed; nothing to run")
            return 0
    if out.exists():
        shutil.rmtree(out)
    (out / "logs").mkdir(parents=True)
    manifest = {
        "kind": "nightly",
        "revision": revision,
        "tree": git(root, "rev-parse", "HEAD^{tree}"),
        "host": platform.platform(),
        "toolchain": {
            "rustc": version(("rustc", "-V")),
            "cargo": version(("cargo", "-V")),
            "python": platform.python_version(),
        },
        "started": datetime.now(timezone.utc).isoformat(timespec="seconds"),
        "jobs": [],
        "status": "running",
    }
    if any(NIGHTLY in command for commands in jobs.values() for command in commands):
        manifest["toolchain"]["nightly"] = version(("rustc", NIGHTLY, "-V"))
    status = "pass"
    try:
        for job, commands in jobs.items():
            record = {"name": job, "status": "pass", "commands": []}
            manifest["jobs"].append(record)
            discard_reports(root, job)
            for index, argv in enumerate(commands):
                log = out / "logs" / f"{job}-{index}.log"
                started = time.monotonic()
                result = run_command(argv, root, log, timeout)
                record["commands"].append(
                    {
                        "argv": list(argv),
                        "exit": result,
                        "seconds": round(time.monotonic() - started, 1),
                        "log": log.relative_to(out).as_posix(),
                    }
                )
                if result != 0:
                    record["status"] = "fail"
                    status = "fail"
                    break
            retain(root, job, out)
            print(f"nightly: {job} {record['status']}", flush=True)
        if git(root, "rev-parse", "HEAD") != revision or git(root, "status", "--porcelain"):
            status = "unstable"
    except KeyboardInterrupt:
        manifest["status"] = "interrupted"
        manifest["finished"] = datetime.now(timezone.utc).isoformat(timespec="seconds")
        write_manifest(out, manifest)
        print("nightly: interrupted", file=sys.stderr)
        return 130
    manifest["status"] = status
    manifest["finished"] = datetime.now(timezone.utc).isoformat(timespec="seconds")
    write_manifest(out, manifest)
    print(f"nightly: {status}; manifest at {out / 'manifest.json'}")
    return 0 if status == "pass" else 1


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--out", type=Path, default=DEFAULT_OUT, help="evidence directory root")
    parser.add_argument("--job", action="append", choices=tuple(JOBS), help="run only this job")
    parser.add_argument("--timeout-hours", type=float, default=DEFAULT_TIMEOUT_HOURS)
    parser.add_argument("--force", action="store_true", help="run even if this revision passed")
    args = parser.parse_args(argv)
    if sys.platform != "linux":
        parser.error("the nightly tier runs on Linux; on Windows run it inside WSL")
    jobs = {name: JOBS[name] for name in args.job} if args.job else JOBS
    try:
        return run_nightly(
            ROOT, args.out, jobs=jobs, timeout=args.timeout_hours * 3600, force=args.force
        )
    except NightlyError as error:
        print(error, file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
