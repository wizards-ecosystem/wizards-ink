"""Build and fuzz the AFL targets from their kept seeds, and write target/fuzz-matrix/execution.json.

The fuzz crate's seed test replays every seed and regression on every change; this script only runs campaigns.
"""

import argparse
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "target" / "fuzz-matrix"
BUILD = ROOT / "target" / "fuzz-build"
MANIFEST = ROOT / "fuzz" / "Cargo.toml"
BUILD_SECONDS = 3600
KILL_SLACK_SECONDS = 120
ENV = {
    **os.environ,
    "AFL_NO_UI": "1",
    "AFL_SKIP_CPUFREQ": "1",
    "CARGO_INCREMENTAL": "0",
    "CARGO_NET_OFFLINE": "true",
    "CARGO_TARGET_DIR": str(BUILD),
    "RUSTC_WRAPPER": str(ROOT / "scripts" / "fuzz_rustc.py"),
}


def run(argv, log, seconds, stdin=None):
    """Run in its own process group under a wall-clock deadline; the log goes straight to a file."""
    with open(log, "wb") as out:
        process = subprocess.Popen(
            argv, cwd=ROOT, env=ENV, stdin=stdin, stdout=out, stderr=subprocess.STDOUT,
            start_new_session=True,
        )
        try:
            code = process.wait(seconds)
            reason = None if code == 0 else f"exited with code {code}"
        except subprocess.TimeoutExpired:
            code, reason = None, f"exceeded its {seconds}-second deadline"
        finally:
            try:
                os.killpg(process.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            process.wait()
    return reason


def targets():
    """The fuzz crate's `[[bin]]` targets, as its manifest declares them."""
    done = subprocess.run(
        ["cargo", "metadata", "--manifest-path", str(MANIFEST), "--no-deps", "--format-version", "1",
         "--offline"],
        cwd=ROOT, env=ENV, capture_output=True, text=True, check=True,
    )
    return [
        target["name"]
        for package in json.loads(done.stdout)["packages"]
        if Path(package["manifest_path"]) == MANIFEST
        for target in package["targets"]
        if "bin" in target["kind"]
    ]


def seeds(target):
    for kind in ("corpus", "regressions"):
        directory = ROOT / "fuzz" / kind / target
        for path in sorted(directory.rglob("*")):
            if path.is_file() and path.name != ".gitkeep":
                yield f"{kind}-{path.relative_to(directory)}".replace("/", "_"), path


def afl_stats(path):
    stats = {}
    for line in path.read_text().splitlines():
        key, _, value = line.partition(":")
        stats[key.strip()] = value.strip()
    return stats


def fuzz_target(target, seconds):
    root = OUT / "targets" / target
    staged = root / "input"
    afl_out = root / "afl-output"
    staged.mkdir(parents=True)
    binary = BUILD / "fuzz" / target
    for name, path in seeds(target):
        shutil.copyfile(path, staged / name)
    if not any(staged.iterdir()):
        return {"status": "fail", "failure": "no corpus or regression seeds"}

    argv = [
        "cargo", "afl", "fuzz", "-i", staged, "-o", afl_out, "-s", "1", "-Z", "-m", "none",
        "-t", "30000", "-V", seconds, "--", binary,
    ]
    reason = run([str(part) for part in argv], root / "fuzz.log", seconds + KILL_SLACK_SECONDS)
    default = afl_out / "default"
    try:
        stats = afl_stats(default / "fuzzer_stats")
        run_time = int(stats["run_time"])
        found = {
            kind: len([p for p in (default / kind).glob("id*")]) for kind in ("crashes", "hangs")
        }
    except (OSError, KeyError, ValueError):
        return {"status": "fail", "failure": reason or "AFL wrote no usable fuzzer_stats"}
    report = {
        "afl_stats": {
            "requested_seconds": seconds,
            "run_time": run_time,
            "execs_done": int(stats.get("execs_done", 0)),
            "corpus_count": int(stats.get("corpus_count", 0)),
        },
        "crashes": found["crashes"],
        "hangs": found["hangs"],
    }
    if reason:
        failure = f"afl {reason}"
    elif run_time < seconds:
        failure = f"ran {run_time} of the requested {seconds} seconds"
    elif found["crashes"] or found["hangs"]:
        failure = f"AFL found {found['crashes']} crash(es) and {found['hangs']} hang(s)"
    else:
        return {**report, "status": "pass"}
    return {**report, "status": "fail", "failure": failure}


def version(*argv):
    done = subprocess.run(argv, cwd=ROOT, env=ENV, capture_output=True, text=True)
    return (done.stdout.strip() or done.stderr.strip()).splitlines()[0]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    declared = targets()
    parser.add_argument("--target", action="append", choices=declared, help="repeatable; default all")
    parser.add_argument("--seconds-per-target", type=int, default=300)
    args = parser.parse_args()
    chosen = list(dict.fromkeys(args.target or declared))
    seconds = args.seconds_per_target
    if seconds <= 0:
        parser.error("--seconds-per-target must be positive")

    shutil.rmtree(OUT, ignore_errors=True)
    OUT.mkdir(parents=True)
    report = {
        "status": "fail",
        "tools": {"cargo_afl": version("cargo", "afl", "--version"), "rustc": version("rustc", "--version")},
        "targets": {},
    }
    build = ["cargo", "afl", "build", "--manifest-path", str(MANIFEST), "--locked", "--profile", "fuzz"]
    for target in chosen:
        build += ["--bin", target]
    reason = run(build, OUT / "build.log", BUILD_SECONDS)
    if reason:
        report["failure"] = f"build {reason}"
    else:
        for target in chosen:
            report["targets"][target] = fuzz_target(target, seconds)
            print(f"{target}: {report['targets'][target]['status']}", flush=True)
        failed = [name for name, result in report["targets"].items() if result["status"] != "pass"]
        if failed:
            report["failure"] = f"{failed[0]}: {report['targets'][failed[0]]['failure']}"
        else:
            report["status"] = "pass"
    (OUT / "execution.json").write_text(json.dumps(report, indent=2) + "\n")
    if report["status"] != "pass":
        print(report["failure"], file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
