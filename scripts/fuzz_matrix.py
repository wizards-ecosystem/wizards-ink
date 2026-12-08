"""Build and fuzz the AFL targets, and write target/fuzz-matrix/execution.json.

Each campaign starts from the target's tracked seeds and regressions and the corpus kept between runs under
`--corpus`, outside the tree; after it, the queue is minimised with `cargo afl cmin` and kept there, as OSS-Fuzz
keeps and prunes its corpora. Targets run side by side, `--jobs` at a time. `engine_parties` mutates through the
generator (`fuzz/mutator`) instead of AFL's byte havoc. A crash of a target whose input is the generator's choices is
written out as its program and reduced by `wzi reduce` beside it. The fuzz crate's seed test replays every seed and
regression on every change; this script only runs campaigns.
"""

import argparse
from concurrent.futures import ThreadPoolExecutor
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
DEFAULT_CORPUS = Path.home() / "wizzy-fuzz-corpus"
BUILD_SECONDS = 3600
KILL_SLACK_SECONDS = 120
CMIN_SECONDS = 1800
# The targets whose input is the generator's choices, and the mutator that edits them as choices.
MUTATORS = {"engine_parties": "wizards-ink-fuzz-mutator"}
# The targets whose input names a generated program, which `fuzz/examples/triage.rs` writes out and judges.
GENERATED = ("backend_differential", "engine_parties")
# Built without AFL's instrumentation: the mutators, and the reducer with its judge.
PLAIN_BUILD = ROOT / "target" / "fuzz-plain"
REDUCE_SECONDS = 3600
ENV = {
    **os.environ,
    "AFL_NO_UI": "1",
    "AFL_NO_AFFINITY": "1",
    "AFL_SKIP_CPUFREQ": "1",
    "CARGO_INCREMENTAL": "0",
    "CARGO_NET_OFFLINE": "true",
    "CARGO_TARGET_DIR": str(BUILD),
    "RUSTC_WRAPPER": str(ROOT / "scripts" / "fuzz_rustc.py"),
}


def run(argv, log, seconds, env=ENV):
    """Run in its own process group under a wall-clock deadline; the log goes straight to a file."""
    with open(log, "wb") as out:
        process = subprocess.Popen(
            argv, cwd=ROOT, env=env, stdout=out, stderr=subprocess.STDOUT,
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


def mutator_library(target):
    crate = MUTATORS[target]
    return PLAIN_BUILD / "fuzz" / f"lib{crate.replace('-', '_')}.so"


def plain_build(argv, log):
    env = {key: value for key, value in os.environ.items() if not key.startswith(("AFL_", "RUSTC_WRAPPER"))}
    env["CARGO_TARGET_DIR"] = str(PLAIN_BUILD)
    return run(["cargo", "build", "--locked", "--offline", "--profile", "fuzz", *argv], log, BUILD_SECONDS, env)


def reduce_crashes(target, result):
    """Write each crash's program and reduce it against the same failure; the report counts the reductions."""
    crashes = OUT / "targets" / target / "afl-output" / "default" / "crashes"
    triage = PLAIN_BUILD / "fuzz" / "examples" / "triage"
    reduced = 0
    for crash in sorted(crashes.glob("id*")):
        program = crash.with_name(f"{crash.name}.wzi")
        found = subprocess.run(
            [str(triage), "program", target, str(crash), str(program)], cwd=ROOT, capture_output=True, text=True
        )
        if found.returncode != 0:
            continue
        log = crashes / f"{crash.name}.reduce.log"
        judge = [str(triage), "judge", target, found.stdout.strip(), "{}"]
        argv = [str(PLAIN_BUILD / "fuzz" / "wzi"), "reduce", str(program), "--timeout", "120", "--", *judge]
        if run(argv, log, REDUCE_SECONDS) is None:
            reduced += 1
    result["reduced"] = reduced


def keep(target, queue, kept, binary, log):
    """Replace the kept corpus with the minimised union of what it held and what this run queued."""
    merged = kept.parent / f"{target}.merged"
    shutil.rmtree(merged, ignore_errors=True)
    argv = ["cargo", "afl", "cmin", "-i", str(queue), "-o", str(merged), "-t", "30000", "-m", "none", "--", str(binary)]
    reason = run(argv, log, CMIN_SECONDS)
    if reason or not merged.is_dir() or not any(merged.iterdir()):
        return reason or "cmin kept nothing"
    shutil.rmtree(kept, ignore_errors=True)
    merged.rename(kept)
    return None


def fuzz_target(target, seconds, corpus):
    root = OUT / "targets" / target
    staged = root / "input"
    afl_out = root / "afl-output"
    staged.mkdir(parents=True)
    binary = BUILD / "fuzz" / target
    for name, path in seeds(target):
        shutil.copyfile(path, staged / name)
    kept = corpus / target
    if kept.is_dir():
        for path in kept.iterdir():
            shutil.copyfile(path, staged / f"kept-{path.name}")
    if not any(staged.iterdir()):
        return {"status": "fail", "failure": "no corpus or regression seeds"}

    env = ENV
    if target in MUTATORS:
        env = {**ENV, "AFL_CUSTOM_MUTATOR_LIBRARY": str(mutator_library(target)), "AFL_CUSTOM_MUTATOR_ONLY": "1"}
    argv = [
        "cargo", "afl", "fuzz", "-i", staged, "-o", afl_out, "-s", "1", "-Z", "-m", "none",
        "-t", "30000", "-V", seconds, "--", binary,
    ]
    # AFL's -V clock starts once the seeds are calibrated, which takes minutes for a target that runs for seconds.
    reason = run([str(part) for part in argv], root / "fuzz.log", 2 * seconds + KILL_SLACK_SECONDS, env)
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
            "execs_per_sec": round(int(stats.get("execs_done", 0)) / max(run_time, 1), 2),
            "corpus_count": int(stats.get("corpus_count", 0)),
            "corpus_found": int(stats.get("corpus_found", 0)),
            "bitmap_cvg": stats.get("bitmap_cvg", ""),
        },
        "mutator": MUTATORS.get(target, "afl"),
        "crashes": found["crashes"],
        "hangs": found["hangs"],
    }
    if not reason and (default / "queue").is_dir():
        kept_failure = keep(target, default / "queue", kept, binary, root / "cmin.log")
        if kept_failure:
            reason = f"keeping the corpus failed: {kept_failure}"
        else:
            report["kept"] = len(list(kept.iterdir()))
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
    parser.add_argument("--jobs", type=int, default=1, help="targets fuzzed side by side")
    parser.add_argument("--corpus", type=Path, default=DEFAULT_CORPUS, help="kept corpus root, outside the tree")
    args = parser.parse_args()
    chosen = list(dict.fromkeys(args.target or declared))
    seconds = args.seconds_per_target
    if seconds <= 0 or args.jobs <= 0:
        parser.error("--seconds-per-target and --jobs must be positive")
    corpus = args.corpus.resolve()
    if corpus == ROOT or ROOT in corpus.parents:
        parser.error("the kept corpus lives outside the tree")
    corpus.mkdir(parents=True, exist_ok=True)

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
    mutators = sorted({MUTATORS[target] for target in chosen if target in MUTATORS})
    if not reason and mutators:
        reason = plain_build([arg for crate in mutators for arg in ("-p", crate)], OUT / "mutator-build.log")
    if reason:
        report["failure"] = f"build {reason}"
    else:
        with ThreadPoolExecutor(max_workers=args.jobs) as pool:
            results = pool.map(lambda target: (target, fuzz_target(target, seconds, corpus)), chosen)
            for target, result in results:
                report["targets"][target] = result
                print(f"{target}: {result['status']}", flush=True)
        crashed = [name for name in GENERATED if report["targets"].get(name, {}).get("crashes")]
        if crashed:
            failure = plain_build(["-p", "wzi", "--bin", "wzi"], OUT / "reducer-build.log") or plain_build(
                ["-p", "wizards-ink-fuzz", "--example", "triage"], OUT / "triage-build.log"
            )
            for target in crashed:
                if failure:
                    report["targets"][target]["reduced"] = f"build {failure}"
                else:
                    reduce_crashes(target, report["targets"][target])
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
