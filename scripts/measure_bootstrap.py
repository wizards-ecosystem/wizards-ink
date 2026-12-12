"""Measure A and B from a completed Linux bootstrap without rebuilding them.

    python3 scripts/measure_bootstrap.py --out /path/to/bootstrap --release 0.3.0 --levels 2026 --cpu 7

The result is JSON on stdout. Times include process startup and output writes; hashing and
comparison are outside the timed interval. The self image must also equal first/B.wzm.
"""

import argparse
import hashlib
import json
import os
import platform
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BLOCK = 1024 * 1024


class MeasurementError(Exception):
    pass


def fingerprint(path):
    with path.open("rb") as source:
        return {"bytes": path.stat().st_size, "sha256": hashlib.file_digest(source, "sha256").hexdigest()}


def tree_fingerprint(root):
    digest = hashlib.sha256()
    count = 0
    for path in sorted(root.rglob("*")):
        if path.is_symlink():
            raise MeasurementError(f"symlink in measurement inputs: {path}")
        if path.is_file():
            relative = path.relative_to(root).as_posix().encode("utf-8")
            digest.update(len(relative).to_bytes(8, "big"))
            digest.update(relative)
            with path.open("rb") as source:
                digest.update(hashlib.file_digest(source, "sha256").digest())
            count += 1
        elif not path.is_dir():
            raise MeasurementError(f"non-regular measurement input: {path}")
    return {"files": count, "sha256": digest.hexdigest()}


def identical(left, right):
    left.seek(0)
    right.seek(0)
    while True:
        a = left.read(BLOCK)
        b = right.read(BLOCK)
        if a != b:
            return False
        if not a:
            return True


def positive(value):
    found = int(value)
    if found < 1:
        raise argparse.ArgumentTypeError("must be positive")
    return found


def measure(stage, argv, cwd, input_path, output):
    with tempfile.TemporaryFile() as errors:
        source = input_path.open("rb") if input_path is not None else open(os.devnull, "rb")
        with source:
            started = time.perf_counter_ns()
            child = subprocess.Popen(
                [str(stage), *argv], cwd=cwd, env={}, stdin=source, stdout=output, stderr=errors
            )
            _, status, usage = os.wait4(child.pid, 0)
            elapsed_ns = time.perf_counter_ns() - started
            child.returncode = os.waitstatus_to_exitcode(status)
        errors.seek(0)
        detail = errors.read(4096)
        if child.returncode != 0 or detail:
            raise MeasurementError(
                f"{stage.name} {argv[0]} exited {child.returncode}; stderr: "
                f"{detail.decode('utf-8', errors='backslashreplace')!r}"
            )
        output.flush()
        output.seek(0, os.SEEK_END)
        output_bytes = output.tell()
        output.seek(0)
        digest = hashlib.file_digest(output, "sha256").hexdigest()
        return {
            "stage": stage.name,
            "wall_seconds": elapsed_ns / 1_000_000_000,
            "cpu_seconds": usage.ru_utime + usage.ru_stime,
            "peak_memory_bytes": usage.ru_maxrss * 1024,
            "peak_memory_mb": usage.ru_maxrss * 1024 / 1_000_000,
            "output_bytes": output_bytes,
            "output_sha256": digest,
        }


def run(args):
    if platform.system() != "Linux" or not hasattr(os, "wait4"):
        raise MeasurementError("this measurement requires Linux wait4 and Linux peak RSS units")
    if args.cpu is not None:
        available = os.sched_getaffinity(0)
        if args.cpu not in available:
            raise MeasurementError(f"CPU {args.cpu} is outside the available affinity {sorted(available)}")
        os.sched_setaffinity(0, {args.cpu})
    affinity = sorted(os.sched_getaffinity(0))
    build = args.out.resolve() / "builds" / "first"
    stages = {name: build / name for name in ("A", "B")}
    word_count = args.input.resolve()
    formatting = build / "compiler" / "src" / "bodies.wzi"
    expected = build / "B.wzm"
    for path in [*stages.values(), word_count, formatting, expected]:
        if not path.is_file():
            raise MeasurementError(f"missing file: {path}")
    for path in (build / "compiler", build / "std"):
        if not path.is_dir():
            raise MeasurementError(f"missing directory: {path}")
    cases = [
        ("format", ["fmt"], formatting, args.rounds),
        ("check", ["check", "std"], word_count, args.rounds),
        ("image", ["image", "std", word_count.name], word_count, args.rounds),
        ("self_image", ["project-image", "compiler", "std", args.release, args.levels], None, args.self_rounds),
    ]
    result = {
        "bootstrap": str(args.out.resolve()),
        "system": {"platform": platform.platform(), "machine": platform.machine(), "affinity": affinity},
        "release": args.release,
        "levels": args.levels,
        "stages": {
            name: {**fingerprint(path), "size_mb": path.stat().st_size / 1_000_000}
            for name, path in stages.items()
        },
        "inputs": {"format": {"path": str(formatting), **fingerprint(formatting)},
                   "program": {"path": str(word_count), **fingerprint(word_count)},
                   "expected_self_image": fingerprint(expected),
                   "compiler_tree": tree_fingerprint(build / "compiler"),
                   "standard_tree": tree_fingerprint(build / "std")},
        "cases": [],
    }
    for name, argv, input_path, rounds in cases:
        rows = []
        with tempfile.TemporaryFile() as reference:
            for position, letter in enumerate("ABBA" * rounds):
                with tempfile.TemporaryFile() as output:
                    row = measure(stages[letter], argv, build, input_path, output)
                    if position == 0:
                        output.seek(0)
                        while chunk := output.read(BLOCK):
                            reference.write(chunk)
                        reference.flush()
                    elif not identical(reference, output):
                        raise MeasurementError(f"{name}: {letter} output differs from the first A output")
                    rows.append(row)
            if name == "self_image":
                with expected.open("rb") as image:
                    if not identical(reference, image):
                        raise MeasurementError("self_image output differs from first/B.wzm")
        medians = {
            stage: {key: statistics.median(row[key] for row in rows if row["stage"] == stage)
                    for key in ("wall_seconds", "cpu_seconds", "peak_memory_bytes", "peak_memory_mb")}
            for stage in stages
        }
        result["cases"].append({"name": name, "arguments": argv, "samples": rows, "medians": medians})
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", required=True, type=Path, help="bootstrap --out directory")
    parser.add_argument("--release", required=True, help="release used for the bootstrap")
    parser.add_argument("--levels", required=True, help="comma-separated levels used for the bootstrap")
    parser.add_argument("--cpu", type=int, help="pin the measurement and child processes to this logical CPU")
    parser.add_argument("--input", type=Path, default=ROOT / "examples/v0.1/word_count.wzi")
    parser.add_argument("--rounds", type=positive, default=3, help="ABBA repetitions for format, check, and image")
    parser.add_argument("--self-rounds", type=positive, default=1, help="ABBA repetitions for self image")
    args = parser.parse_args()
    try:
        print(json.dumps(run(args), indent=2))
    except (MeasurementError, OSError, ValueError) as error:
        print(f"measurement failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
