"""Run the nightly tier unattended and retain its evidence (ADR-0148).

Runs every nightly job of `.github/workflows/ci.yml` at the clean HEAD, one after
another, each command under a deadline, and writes `<out>/<revision>/manifest.json`:
the revision, host, toolchain, each command's exit and time, and the SHA-256 of every
retained file. A job's own reports are deleted before it runs and copied beside its logs
after; build trees are not.
A revision that already passed is not run again. `scripts/declare_rows.py` cites the
manifest.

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
from contextlib import nullcontext
from datetime import datetime, timezone
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PY = sys.executable
DEFAULT_OUT = Path.home() / "wizzy-nightly"
DEFAULT_TIMEOUT_HOURS = 4.0

# A command nested inside another stands for the lines it printed to stdout when it ran
# earlier in the same job. A command that sets the environment ci.yml gives its job starts
# with `env` and those assignments.
Command = tuple["str | Command", ...]

# The Miri and sanitizer jobs need nightly features; the channel is pinned by date so a
# manifest names the compiler that produced it, and moving it is a change of its own.
NIGHTLY = "+nightly-2026-09-01"

MIRI_FILTERS = (PY, "scripts/miri_scope.py", "--filters")

JOBS: dict[str, tuple[Command, ...]] = {
    "compiler-memory": ((PY, "scripts/compiler_memory_gate.py"),),
    "fuzz": ((PY, "scripts/fuzz_matrix.py"),),
    "miri": (
        MIRI_FILTERS,
        (
            "cargo", NIGHTLY, "llvm-cov", "--lcov", "--output-path", "target/miri-scope.lcov",
            "-p", "wizc", "--lib", "--locked", "--", MIRI_FILTERS,
        ),
        (PY, "scripts/miri_scope.py", "--check", "target/miri-scope.lcov"),
        ("cargo", NIGHTLY, "miri", "setup"),
        (
            "cargo", NIGHTLY, "miri", "test", "-p", "wizrt", "--locked", "--",
            "--skip", "every_single_byte_mutation_is_refused_or_canonical",
        ),
        (
            "cargo", NIGHTLY, "miri", "test", "-p", "wizc", "--lib", "--locked", "--",
            MIRI_FILTERS, "--test-threads=1",
        ),
    ),
    "asan": (
        (
            "env", "RUSTFLAGS=-Zsanitizer=address", "ASAN_OPTIONS=detect_leaks=1",
            "cargo", NIGHTLY, "test", "-Zbuild-std", "--target", "x86_64-unknown-linux-gnu",
            "-p", "wizc", "--lib", "--locked", "--", "interp::",
        ),
        (
            "env", "RUSTFLAGS=-Zsanitizer=address",
            "ASAN_OPTIONS=detect_leaks=1:detect_stack_use_after_return=0",
            "cargo", NIGHTLY, "test", "-Zbuild-std", "--target", "x86_64-unknown-linux-gnu",
            "-p", "wizc", "--lib", "--locked", "--", "native::",
        ),
    ),
    "soak": (
        ("cargo", "test", "--release", "--locked", "--", "--ignored", "--nocapture"),
        (
            "env", "WIZZY_EVERY_STOP=1",
            "cargo", "test", "--release", "--locked", "-p", "wizc", "--lib",
        ),
    ),
    "coverage": (("cargo", "llvm-cov", "--workspace", "--locked", "--summary-only"),),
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
    "miri": ("target", ("miri-scope.lcov",)),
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


def run_command(
    argv: tuple[str, ...], root: Path, log: Path, timeout: float, errors: Path | None
) -> str | int:
    """The exit code, or "timeout" after the whole process group is killed.

    Stderr joins the log unless `errors` names its own file.
    """
    resolved = shutil.which(argv[0]) or argv[0]
    separate = open(errors, "wb") if errors else nullcontext(subprocess.STDOUT)
    with open(log, "wb") as out, separate as err:
        child = subprocess.Popen(
            [resolved, *argv[1:]],
            cwd=root,
            stdin=subprocess.DEVNULL,
            stdout=out,
            stderr=err,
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


def check_inputs(jobs: dict[str, tuple[Command, ...]]) -> None:
    for job, commands in jobs.items():
        for index, command in enumerate(commands):
            for word in command:
                if isinstance(word, tuple) and word not in commands[:index]:
                    raise NightlyError(
                        f"{job}: command {index} reads the output of {word!r}, "
                        "which does not run before it in the job"
                    )


def expand(command: Command, printed: dict[Command, list[str]]) -> tuple[str, ...]:
    words: list[str] = []
    for word in command:
        words += printed[word] if isinstance(word, tuple) else [word]
    return tuple(words)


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
    run=run_command,
) -> int:
    check_inputs(jobs)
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
            inputs = {word for command in commands for word in command if isinstance(word, tuple)}
            printed: dict[Command, list[str]] = {}
            for index, command in enumerate(commands):
                argv = expand(command, printed)
                log = out / "logs" / f"{job}-{index}.log"
                errors = log.with_suffix(".stderr.log") if command in inputs else None
                started = time.monotonic()
                result = run(argv, root, log, timeout, errors)
                entry = {
                    "argv": list(argv),
                    "exit": result,
                    "seconds": round(time.monotonic() - started, 1),
                    "log": log.relative_to(out).as_posix(),
                }
                if errors:
                    entry["stderr"] = errors.relative_to(out).as_posix()
                record["commands"].append(entry)
                if result != 0:
                    record["status"] = "fail"
                    status = "fail"
                    break
                if command in inputs:
                    printed[command] = log.read_text(encoding="utf-8").splitlines()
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
