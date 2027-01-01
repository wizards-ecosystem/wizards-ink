"""Run a benchmark suite and write one JSON record per commit outside the tree (see README.md).

Counters the toolchain reports (VM instructions, allocations, retains, copy-on-write clones, image
bytes, the compiler's work units) do not depend on the machine's load: they are the regression
signal, and `compare` flags any that moved by more than half a percent. Wall time, peak RSS and
binary size are information, measured with `--time` on a quiet host (ADR-0171, ADR-0176), or with
`--any-load` on a host that is never quiet, which the record then says.
"""

from __future__ import annotations

import argparse
import codecs
import hashlib
import json
import os
import platform
import re
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from collections import Counter
from datetime import datetime, timezone
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
EXE = ".exe" if os.name == "nt" else ""
LIBRARY = {"win32": ".dll", "darwin": ".dylib"}.get(sys.platform, ".so")
TARGET = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")) / "release"
DEFAULT_OUT = Path.home() / "wizzy-bench"
FLAG = 0.005
QUIET_LOAD = 0.3
COMPARED = ("instructions", "allocations", "retains", "cow_clones", "image_bytes", "work", "storage", "user_instructions")

# The runtime workloads: files (the first is main), their Rust baseline, and whether they bind libzstd.
WORKLOADS = {
    "json": (["json.wzi"], "json", False),
    "strings": (["strings.wzi"], "strings", False),
    "maps": (["maps.wzi"], "maps", False),
    "interfaces": (["interfaces.wzi"], "interfaces", False),
    "channels": (["channels.wzi"], "channels", False),
    "graph": (["graph.wzi"], "graph", False),
    "http": (["http.wzi"], None, False),
    "crawl": (["crawl.wzi"], None, False),
    "zstd_control": (["zstd_control.wzi"], "zstd_control", False),
    "zstd_pure": (["zstd_pure.wzi"], "zstd_pure", False),
    "zstd_binding": (["host/zstd_binding.wzi", "host/zstd_errors.wzi"], None, True),
}
MEMORY = ("alloc_churn", "cow_unique", "cow_shared", "green_fanout", "deep_drop", "frame_reuse", "list_map_churn")
SHAPES = ("regular", "irregular", "holes")
ZSTD_SOURCES = ROOT / "crates/wizc/tests/fixtures/native/zstd/lib"


class BenchError(Exception):
    """A benchmark could not run or gave a wrong answer: the record would measure nothing."""


def capture(argv: list[str], stdin: bytes = b"", cwd: Path = ROOT) -> str:
    done = subprocess.run(argv, input=stdin, capture_output=True, cwd=cwd)
    if done.returncode != 0:
        raise BenchError(f"{' '.join(argv)} exited {done.returncode}: {done.stderr.decode(errors='replace')[-2000:]}")
    return done.stdout.decode()


def binary(name: str) -> Path:
    return TARGET / f"{name}{EXE}"


def build() -> None:
    capture(["cargo", "build", "--release", "--locked", "-p", "wzi"])
    capture(["cargo", "build", "--release", "--locked", "-p", "wizc", "--example", "runtime_bench", "--example", "memory_bench", "--example", "scale_bench"])


def bench() -> Path:
    return TARGET / "examples" / f"runtime_bench{EXE}"


def stdin_of(source: Path) -> bytes:
    lines = [line.removeprefix("// stdin: ") for line in source.read_text(encoding="utf-8").splitlines() if line.startswith("// stdin: ")]
    return codecs.decode("".join(lines), "unicode_escape").encode("latin-1")


def counted(arguments: list[str], stdin: bytes = b"", native: bool = False) -> dict:
    report = json.loads(capture([str(bench()), "count-native" if native else "count", *arguments], stdin))
    counters = report["counters"]
    return {
        "output": report["output"],
        "instructions": counters["instructions"]["total"],
        "allocations": counters["allocations"],
        "retains": counters["retains"],
        "releases": counters["releases"],
        "cow_clones": counters["cow_clones"],
        "image_bytes": report["image_bytes"],
        "counters": counters,
    }


def golden(row: dict, expected: Path) -> None:
    if not expected.is_file():
        raise BenchError(f"missing expected output {expected.name}")
    if row["output"] != expected.read_text(encoding="utf-8"):
        raise BenchError(f"{row['name']}: output differs from {expected.name}")


def build_zstd(directory: Path) -> Path | None:
    compiler = "gcc" if os.name == "nt" else "cc"
    if shutil.which(compiler) is None:
        return None
    # A loaded DLL finds only what lies beside it or in System32, so it links MinGW's own libraries statically.
    host = ["-static", "-Wl,--export-all-symbols"] if os.name == "nt" else []
    sources = [str(path) for part in ("common", "compress", "decompress") for path in sorted((ZSTD_SOURCES / part).glob("*.c"))]
    includes = [f"-I{ZSTD_SOURCES / part}" for part in ("common", "compress", "decompress", ".")]
    library = directory / f"libzstd{LIBRARY}"
    capture([compiler, "-shared", "-fPIC", "-w", "-O2", *host, "-DZSTD_DISABLE_ASM", "-DXXH_NAMESPACE=ZSTD_", *includes, *sources, "-o", str(library)])
    return library


def quiet() -> str | None:
    """Why the host is not quiet enough to time, or None."""
    if not hasattr(os, "getloadavg"):
        return "this host reports no load average"
    load = os.getloadavg()[0]
    return None if load < QUIET_LOAD else f"one-minute load {load:.2f}, not under {QUIET_LOAD}"


def spread(samples: list[float]) -> dict:
    return {"median": statistics.median(samples), "min": min(samples), "max": max(samples), "n": len(samples)}


def timed_runs(runs: list[dict]) -> dict:
    samples = [run["samples_ns"] for run in runs]
    return {
        "samples_ns": samples,
        "ns": spread([sample for group in samples for sample in group]),
        "checksums": sorted({run["checksum"] for run in runs}),
    }


def timed_vm(arguments: list[str], args: argparse.Namespace, program: tuple[str, ...] = ()) -> dict:
    runs = [
        json.loads(capture([str(bench()), "vm", *arguments, "--warmups", str(args.warmups), "--samples", str(args.samples), "--", *program]))
        for _ in range(args.processes)
    ]
    return {
        **timed_runs(runs),
        "peak_rss": max((run["peak_rss"] or 0) for run in runs) or None,
        "peak_rss_before_samples": max((run["peak_rss_before_samples"] or 0) for run in runs) or None,
        "latency": [line for run in runs for line in run["latency"]],
    }


def timed_rust(name: str, args: argparse.Namespace) -> dict:
    runs = [
        json.loads(capture([str(bench()), "rust", name, "--warmups", str(args.warmups), "--samples", str(args.samples)]))
        for _ in range(args.processes)
    ]
    return timed_runs(runs)


def perf_usable() -> str | None:
    """Why `perf stat` cannot count user instructions here, or None."""
    if shutil.which("perf") is None:
        return "perf is not installed"
    done = subprocess.run(["perf", "stat", "-x,", "-e", "instructions:u", "true"], capture_output=True, text=True)
    if done.returncode != 0 or not re.match(r"^\d+,", done.stderr.strip().splitlines()[-1] if done.stderr.strip() else ""):
        return "perf stat cannot count instructions:u (perf_event_paranoid?)"
    return None


def user_instructions(argv: list[str]) -> int:
    done = subprocess.run(["perf", "stat", "-x,", "-e", "instructions:u", *argv], capture_output=True, text=True, cwd=ROOT)
    if done.returncode != 0:
        raise BenchError(f"{' '.join(argv)} exited {done.returncode} under perf: {done.stderr[-2000:]}")
    return int(done.stderr.strip().splitlines()[-1].split(",")[0])


def runtime(args: argparse.Namespace) -> list[dict]:
    rows = []
    with tempfile.TemporaryDirectory() as scratch:
        library = build_zstd(Path(scratch))
        for directory in ("are-we-fast-yet", "benchmarks-game"):
            for source in sorted((HERE / directory).glob("*.wzi")):
                name = f"{directory}/{source.stem}"
                if args.only and source.stem not in args.only:
                    continue
                stdin = stdin_of(source)
                row = {"name": name, **counted([str(source)], stdin)}
                golden(row, source.with_suffix(".stdout"))
                # Every sample runs in one process, so only the first would find its standard input.
                if args.timing and not stdin:
                    row["time"] = {"vm": timed_vm([str(source)], args)}
                rows.append(row)
                print(describe(row), flush=True)
        for name, (files, baseline, needs_library) in WORKLOADS.items():
            if args.only and name not in args.only:
                continue
            arguments = [str(HERE / "runtime" / file) for file in files]
            if needs_library:
                if library is None:
                    rows.append({"name": f"runtime/{name}", "skipped": "no C compiler to build libzstd with"})
                    continue
                arguments += ["--library", f"libzstd={library}"]
            row = {"name": f"runtime/{name}"}
            # A program that talks to the host network is scheduled by its I/O, so its counts are not deterministic.
            if "std.http" not in (HERE / "runtime" / files[0]).read_text(encoding="utf-8"):
                row.update(counted(arguments))
            if args.timing:
                row["time"] = {"vm": timed_vm(arguments, args, ("latency",) if name == "http" else ())}
                if row["time"]["vm"]["checksums"] == [None]:
                    raise BenchError(f"{name} printed no checksum line")
                if baseline:
                    row["time"]["rust"] = timed_rust(baseline, args)
                    if row["time"]["rust"]["checksums"] != row["time"]["vm"]["checksums"]:
                        raise BenchError(f"{name}: the VM and Rust checksums differ")
            rows.append(row)
            print(describe(row), flush=True)
    if args.timing:
        hello = [str(binary("wzi")), "run", str(ROOT / "examples/v0.1/hello.wzi")]
        capture(hello)
        samples = []
        for _ in range(args.samples * args.processes):
            begin = time.perf_counter_ns()
            capture(hello)
            samples.append(time.perf_counter_ns() - begin)
        rows.append({"name": "startup/wzi run hello", "time": {"process": {"ns": spread(samples), "samples_ns": samples}}})
        print(describe(rows[-1]), flush=True)
    return rows


def memory_time(runs: list[dict], row: dict) -> dict:
    for sample in runs:
        if sample["output"] != row["output"]:
            raise BenchError(f"{row['name']}: {sample['implementation']} printed {sample['output']!r}, expected {row['output']!r}")
    samples = [sample["elapsed_ns"] for sample in runs]
    return {"ns": spread(samples), "samples_ns": samples, "iterations": [sample["iterations"] for sample in runs]}


def memory(args: argparse.Namespace) -> list[dict]:
    go = None
    if args.timing and args.go:
        go = TARGET.parent / "memory-bench" / f"go-reference{EXE}"
        go.parent.mkdir(parents=True, exist_ok=True)
        capture([args.go, "build", "-trimpath", "-ldflags=-s -w", "-o", str(go), str(HERE / "memory" / "reference.go")])
    rows = []
    for case in MEMORY:
        if args.only and case not in args.only:
            continue
        source = HERE / "memory" / f"{case}.wzi"
        row = {"name": f"memory/{case}", **counted([str(source)], native=True)}
        golden(row, source.with_suffix(".full.stdout"))
        if args.timing:
            memory_bench = TARGET / "examples" / f"memory_bench{EXE}"
            wizzy = [json.loads(capture([str(memory_bench), str(source)])) for _ in range(args.samples)]
            row["time"] = {"native": memory_time(wizzy, row)}
            if go is not None:
                reference = [json.loads(capture([str(go), case])) for _ in range(args.samples)]
                row["time"]["go"] = memory_time(reference, row)
        rows.append(row)
        print(describe(row), flush=True)
    return rows


def toolchain(directory: Path, wzi: Path) -> Path:
    """The toolchain tree the Wizzy compiler reads: the standard modules, the prelude, the language tables, the
    instruction rows and the `toolchain.toml` of stage 0's `wzi`."""
    sys.path.insert(0, str(ROOT / "scripts"))
    from toolchain import stage_library

    stage_library(directory / "lib" / "wizzy", wzi)
    return directory


def compiler(args: argparse.Namespace) -> list[dict]:
    rows = []
    with tempfile.TemporaryDirectory() as scratch:
        tree = ["--toolchain", str(toolchain(Path(scratch), binary("wzi"))), "internal"]
        # Relative to the guest's working directory, the checkout, so the dump and its counts do not depend on where it is.
        row = {"name": "wizzy/compiler checks itself", **counted([str(ROOT / "compiler"), "--", *tree, "project-bodies", "compiler"])}
        if not row["output"] or row["output"].startswith(("not-yet", "error ")):
            raise BenchError(f"the Wizzy compiler did not check itself: {row['output'][:300]}")
        rows.append(row)
        print(describe(row), flush=True)
        for source in sorted((ROOT / "examples").glob("v0.*/*.wzi")):
            name = f"wizzy/bodies {source.relative_to(ROOT).as_posix()}"
            if args.only and source.stem not in args.only:
                continue
            row = {"name": name, **counted([str(ROOT / "compiler"), "--", *tree, "bodies"], source.read_bytes())}
            rows.append(row)
    print(f"wizzy/bodies over {len(rows) - 1} examples: {sum(row['instructions'] for row in rows[1:]):,} instructions", flush=True)
    scale = TARGET / "examples" / f"scale_bench{EXE}"
    for shape in SHAPES:
        lines = args.lines if args.timing else 10_000
        repeats = ["--repeats", "8", "--clients", "4"] if args.timing else ["--repeats", "1", "--clients", "1"]
        report = json.loads(capture([str(scale), "--lines", str(lines), "--shape", shape, *repeats]))
        if report.get("status") != "measured":
            raise BenchError(f"scale {shape}: {report.get('status')}: {report.get('message') or report.get('cold_open')}")
        usage = report["cold_compiler_usage"]
        row = {"name": f"stage0/cold open {shape} {report['lines']} lines", "work": usage["work"], "storage": usage["storage"], "report": report}
        if args.timing:
            row["time"] = {"cold_open": {"ns": spread([report["cold_open_ns"]])}}
        rows.append(row)
        print(describe(row), flush=True)
    why = perf_usable()
    check = [str(binary("wzi")), "check", "compiler"]
    row = {"name": "stage0/wzi check compiler", "user_instructions": user_instructions(check) if why is None else f"unavailable: {why}"}
    rows.append(row)
    print(describe(row), flush=True)
    return rows


def linked_run(command: list[str], stdin: bytes, expected: bytes, warmups: int, samples: int, processes: int) -> dict:
    def invoke() -> int:
        started = time.perf_counter_ns()
        done = subprocess.run(command, input=stdin, capture_output=True, cwd=ROOT)
        elapsed = time.perf_counter_ns() - started
        if done.returncode or done.stdout != expected:
            raise BenchError(f"{command[0]}: exit {done.returncode}, stdout sha256 {hashlib.sha256(done.stdout).hexdigest()}, expected {hashlib.sha256(expected).hexdigest()}: {done.stderr.decode(errors='replace')[-1000:]}")
        return elapsed

    runs = []
    for _ in range(processes):
        for _ in range(warmups):
            invoke()
        runs.append([invoke() for _ in range(samples)])
    values = [sample for run in runs for sample in run]
    return {
        "ns": {**spread(values), "stdev": statistics.pstdev(values), "cv": statistics.pstdev(values) / statistics.mean(values)},
        "samples_ns": runs,
        "command": command,
        "timing_scope": "wall time including a new process launch for every warmup and sample",
    }


def linked(args: argparse.Namespace) -> list[dict]:
    if not args.time:
        raise BenchError("linked measurements require --time")
    if not args.timing:
        raise BenchError("linked measurements require a quiet host or --any-load")
    if not hasattr(os, "sched_getaffinity"):
        raise BenchError("linked measurements require Linux CPU affinity")
    cpu = min(os.sched_getaffinity(0))
    os.sched_setaffinity(0, {cpu})
    args.cpu = cpu
    candidates = {"candidate": args.candidate.resolve(strict=True)}
    if args.reference_wzi:
        candidates["reference"] = args.reference_wzi.resolve(strict=True)
    args.linked_compilers = {}
    for name, path in candidates.items():
        metadata = path.parent.parent / "lib" / "wizzy" / "toolchain.toml"
        if not metadata.is_file():
            raise BenchError(f"expected staged toolchain metadata at {metadata}")
        args.linked_compilers[name] = {
            "path": str(path),
            "version": capture([str(path), "--version"]).strip(),
            "metadata": file_record(metadata),
            **file_record(path),
        }
    rows = []
    with tempfile.TemporaryDirectory(dir=args.out.resolve()) as scratch:
        for directory in ("are-we-fast-yet", "memory"):
            for source in sorted((HERE / directory).rglob("*.wzi")):
                if args.only and source.stem not in args.only:
                    continue
                expected_path = source.with_suffix(".full.stdout" if directory == "memory" else ".stdout")
                if not expected_path.is_file():
                    raise BenchError(f"missing expected output: {expected_path}")
                expected = expected_path.read_bytes()
                stdin = stdin_of(source)
                name = source.relative_to(HERE).with_suffix("").as_posix()
                row = {"name": name, "source": file_record(source), "expected": file_record(expected_path), "time": {}, "binaries": {}}
                for label, compiler in candidates.items():
                    output = Path(scratch) / f"{name.replace('/', '_')}-{label}{EXE}"
                    command = [str(compiler), "build", str(source), "--output", str(output)]
                    capture(command)
                    row["binaries"][label] = {"build_command": command, **file_record(output)}
                    row["time"][label] = linked_run([str(output)], stdin, expected, args.warmups, args.samples, args.processes)
                if "reference" in row["time"]:
                    candidate = row["time"]["candidate"]["ns"]["median"]
                    reference = row["time"]["reference"]["ns"]["median"]
                    row["comparison"] = {"candidate_over_reference": candidate / reference, "candidate_change_percent": 100 * (candidate / reference - 1)}
                rows.append(row)
                print(describe(row), flush=True)
    if not rows:
        raise BenchError("no linked workloads selected")
    return rows


def describe(row: dict) -> str:
    if "skipped" in row:
        return f"{row['name']:<44} skipped: {row['skipped']}"
    parts = [f"{key} {row[key]:,}" for key in COMPARED if isinstance(row.get(key), int)]
    parts += [f"{key} {row[key]}" for key in COMPARED if isinstance(row.get(key), str)]
    for party, measured in row.get("time", {}).items():
        parts.append(f"{party} {measured['ns']['median'] / 1e6:.2f} ms")
    return f"{row['name']:<44} " + ", ".join(parts)


def file_record(path: Path) -> dict | None:
    if not path.is_file():
        return None
    return {"bytes": path.stat().st_size, "sha256": hashlib.sha256(path.read_bytes()).hexdigest()}


def git(*args: str) -> str:
    return capture(["git", *args]).strip()


def record(args: argparse.Namespace) -> int:
    if args.samples < 1 or args.warmups < 0 or args.processes < 1:
        raise BenchError("samples and processes must be positive; warmups cannot be negative")
    out_base = args.out.resolve()
    if out_base == ROOT or ROOT in out_base.parents:
        raise BenchError("records are kept outside the tree")
    out_base.mkdir(parents=True, exist_ok=True)
    if args.suite != "linked" and not args.no_build:
        build()
    noisy = quiet() if args.time else "not asked for (--time)"
    args.timing = noisy is None or (args.time and args.any_load)
    commit = git("rev-parse", "HEAD")
    clean = not git("status", "--porcelain")
    started = time.time()
    rows = {"runtime": runtime, "memory": memory, "compiler": compiler, "linked": linked}[args.suite](args)
    run = {
        "schema": 1,
        "suite": args.suite,
        "commit": commit,
        "clean": clean,
        "started_unix": started,
        "finished_unix": time.time(),
        "host": {
            "platform": platform.platform(),
            "node": platform.node(),
            "logical_cpus": os.cpu_count(),
            "load_average": os.getloadavg() if hasattr(os, "getloadavg") else None,
        },
        "toolchain": args.linked_compilers["candidate"]["version"] if args.suite == "linked" else capture(["rustc", "--version"]).strip(),
        "time": f"{'measured' if args.timing else 'skipped'}{f': {noisy}' if noisy else ''}",
        "go": "not used" if args.suite == "linked" else args.go or "unavailable: no go on PATH and no --go",
        "parameters": {"samples": args.samples, "warmups": args.warmups, "processes": args.processes, "lines": args.lines},
        "binaries": args.linked_compilers if args.suite == "linked" else {name: file_record(path) for name, path in (("wzi", binary("wzi")), ("runtime_bench", bench()))},
        "rows": rows,
    }
    if args.suite == "compiler":
        run["binaries"]["scale_bench"] = file_record(TARGET / "examples" / f"scale_bench{EXE}")
    if args.suite == "memory" and args.timing:
        run["binaries"]["memory_bench"] = file_record(TARGET / "examples" / f"memory_bench{EXE}")
    if args.suite == "memory" and args.timing and args.go:
        run["go_version"] = capture([args.go, "version"]).strip()
    if args.suite == "linked":
        run["host"]["cpu_affinity"] = [args.cpu]
    if sys.platform == "linux":
        cpuinfo = Path("/proc/cpuinfo").read_text().splitlines()
        run["host"]["cpu_model"] = next((line.split(":", 1)[1].strip() for line in cpuinfo if line.startswith("model name")), platform.machine())
    out = out_base / (commit if clean else f"{commit}-dirty") / f"{args.suite}.json"
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps(run, indent=1) + "\n", encoding="utf-8")
    print(f"{args.suite}: {len(rows)} rows, time {run['time']}; record {out}")
    return 0


def changes(before: dict, after: dict) -> tuple[list[str], int]:
    old = {row["name"]: row for row in before["rows"]}
    lines, flagged = [], 0
    for row in after["rows"]:
        previous = old.get(row["name"])
        if previous is None:
            lines.append(f"| {row['name']} | new | | | |")
            continue
        for key in COMPARED:
            a, b = previous.get(key), row.get(key)
            if not (isinstance(a, int) and isinstance(b, int)) or a == b:
                continue
            delta = (b - a) / a if a else float("inf")
            mark = "**flag**" if abs(delta) > FLAG else ""
            flagged += bool(mark)
            lines.append(f"| {row['name']} | {key} | {a:,} | {b:,} | {delta:+.2%} {mark} |")
        for party, measured in row.get("time", {}).items():
            then = previous.get("time", {}).get(party)
            if then is None:
                continue
            a, b = then["ns"], measured["ns"]
            overlap = a["min"] <= b["max"] and b["min"] <= a["max"]
            change = "~" if overlap else f"{(b['median'] - a['median']) / a['median']:+.1%}"
            lines.append(f"| {row['name']} | {party} median ms | {a['median'] / 1e6:.3f} | {b['median'] / 1e6:.3f} | {change} |")
    lines += [f"| {name} | gone | | | |" for name in old.keys() - {row["name"] for row in after["rows"]}]
    return lines, flagged


def compare(args: argparse.Namespace) -> int:
    before, after = (json.loads(Path(path).read_text(encoding="utf-8")) for path in (args.a, args.b))
    if before["suite"] != after["suite"]:
        raise BenchError(f"{args.a} is a {before['suite']} run and {args.b} a {after['suite']} run")
    lines, flagged = changes(before, after)
    print(f"{after['suite']}: {before['commit'][:12]} -> {after['commit'][:12]}; {flagged} counter(s) moved more than {FLAG:.1%}")
    if lines:
        print("\n| row | measure | before | after | change |\n| --- | --- | ---: | ---: | --- |")
        print("\n".join(lines))
    return 0


def interval(ns: dict) -> str:
    return f"{ns['median'] / 1e6:.3f} ({ns['min'] / 1e6:.3f} to {ns['max'] / 1e6:.3f})"


def memory_results(run: dict) -> list[str]:
    lines = [
        "Native execution after compilation. Counts come from an untimed run. "
        "Times are medians and ranges in ms per iteration. A ratio above one favors Go.",
        "",
    ]
    if "go_version" in run:
        lines += [f"Reference compiled with `{run['go_version']}`.", ""]
    if any("time" in row for row in run["rows"]):
        lines += [f"Each implementation ran in {run['parameters']['samples']} fresh processes per workload. "
                  "Each process warmed up once and measured at least 250 ms.", ""]
    lines += [
        "| Workload | Allocated | Freed | Reused | System allocations | Peak live | Native ms | Go ms | Native / Go |",
        "| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |",
    ]
    for row in run["rows"]:
        counts = row["counters"]
        cells = [f"{counts[key]:,}" for key in ("allocations", "logical_frees", "reuses", "system_allocations", "peak_live")]
        times = row.get("time", {})
        cells += [interval(times[key]["ns"]) if key in times else "" for key in ("native", "go")]
        ratio = times["native"]["ns"]["median"] / times["go"]["ns"]["median"] if "go" in times else None
        cells.append(f"{ratio:.3f}" if ratio is not None else "")
        lines.append(f"| {row['name']} | {' | '.join(cells)} |")
    return lines


def scale_outcome(value: dict) -> dict:
    value = value.get("edit", value)
    outcome = value.get("outcome", value)
    result = {"outcome": {key: outcome[key] for key in ("status", "code", "errors", "candidate") if key in outcome}}
    if "elapsed_ns" in value:
        result["elapsed_ns"] = value["elapsed_ns"]
    return result


def scale_latency(latency: dict) -> dict:
    return {key: latency[key] for key in ("minimum_ns", "maximum_ns", "p50_ns", "p95_ns", "p99_ns", "percentile_method")} | {"count": len(latency["samples"])}


def scale_clients(clients: dict) -> dict:
    if "samples" not in clients:
        return clients
    completed = sorted(sample["end_to_end_ns"] for sample in clients["samples"] if sample.get("outcome", {}).get("status") == "completed")
    outcomes = Counter(tuple(sorted(scale_outcome(sample)["outcome"].items())) for sample in clients["samples"])
    return {key: clients[key] for key in ("clients", "repeats", "wall_ns")} | {
        "completed": len(completed), "requested": clients["clients"] * clients["repeats"],
        "latency": {f"p{p}_ns": completed[(len(completed) * p - 1) // 100] for p in (50, 95, 99)} if completed else {},
        "outcomes": [{"outcome": dict(outcome), "count": count} for outcome, count in sorted(outcomes.items())],
    }


def scale_summary(report: dict) -> dict:
    result = {key: report[key] for key in ("shape", "status", "lines", "modules", "target_lines", "cold_open_ns", "type_at_ns", "fits_ns", "rename_ns", "format_ns", "peak_rss_bytes")}
    result.update({key: scale_outcome(report[key]) for key in (
        "cold_open", "no_op", "implementation_edit", "hover", "completion", "rename", "format", "holes",
        "exported_type", "semantic_summary", "recursive_component", "import_graph")})
    result["cancellation"] = {key: report["cancellation"][key] for key in ("answer_after_cancel_ns", "outcome", "ran_ns", "signalled") if key in report["cancellation"]}
    edits, pairing = report["repeated_edits"], report["prefix_pairing"]
    result["repeated_edits"] = {"requested": edits["requested"], "successful": edits["successful"], "latency": scale_latency(edits["latency"])}
    result["prefix_pairing"] = {"status": pairing["status"]}
    if pairing["status"] == "completed":
        result["prefix_pairing"].update({key: {"latency": scale_latency(pairing[key]["latency"])} for key in ("expected_type", "prefix_typability")})
    result["concurrent_clients"] = scale_clients(report["concurrent_clients"])
    for key, probe in report.items():
        if key.startswith("candidate_"):
            result[key] = scale_outcome(probe) | {name: probe[name] for name in ("source_preserved", "revision_preserved")}
    return result


def scale_results(reports: list[dict]) -> list[str]:
    def ms(ns: int) -> str:
        return f"{ns / 1e6:.3f}"

    def outcome(result: dict, ns: int | None = None) -> str:
        status = result.get("outcome", result)
        label = status.get("code", status["status"])
        if status.get("errors"):
            label = f"{status['errors']} errors"
        elapsed = result.get("elapsed_ns", ns)
        if elapsed is None:
            return label
        return ms(elapsed) if label == "completed" else f"{label} ({ms(elapsed)})"

    lines = [
        "## Stage 0 editor operations",
        "",
        "One sample per operation in ms. A refusal gives time to the refusal. "
        "Peak RSS covers the entire benchmark process for that shape. See the [reference values](README.md#thresholds).",
        "",
        "| Shape | Lines | Modules | Open | No-op | Token edit | Hover | Completion | Rename | Cancel | Peak GiB |",
        "| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |",
    ]
    for report in reports:
        cancel = report["cancellation"]
        rss = report["peak_rss_bytes"]
        cells = [
            report["shape"], f"{report['lines']:,}", str(report["modules"]),
            outcome(report["cold_open"], report["cold_open_ns"]),
            outcome(report["no_op"]), outcome(report["implementation_edit"]),
            outcome(report["hover"], report["type_at_ns"]), outcome(report["completion"], report["fits_ns"]),
            outcome(report["rename"], report["rename_ns"]),
            ms(cancel["answer_after_cancel_ns"]) if cancel.get("outcome") == "compiler-cancelled" else cancel.get("outcome", cancel.get("status")),
            f"{rss / 2**30:.3f}" if rss is not None else "unavailable",
        ]
        lines.append(f"| {' | '.join(cells)} |")
    refusals = {}
    for report in reports:
        if error := report["rename"].get("error"):
            refusals.setdefault(error, []).append(report["shape"])
    for error, shapes in refusals.items():
        lines += ["", f"Rename on {', '.join(shapes)} returned `{error}`."]
    lines += [
        "",
        "### Repeated edits and concurrent queries",
        "",
        "Times in ms use nearest ranks. Client threads submit queries to one serialized session. "
        "Client percentiles include queuing and count only completed replies.",
        "",
        "| Shape | Edits | Edit p50 / p95 | Expected type p50 | Prefix p50 | Clients | Replies | Client p50 / p95 | Wall |",
        "| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |",
    ]
    for report in reports:
        edits = report["repeated_edits"]
        pair = report["prefix_pairing"]
        clients = scale_clients(report["concurrent_clients"])
        edit = edits["latency"]
        cells = [
            report["shape"], f"{edits['successful']}/{edits['requested']}",
            f"{ms(edit['p50_ns'])} / {ms(edit['p95_ns'])}" if edits["successful"] else "",
            *(ms(pair[key]["latency"]["p50_ns"]) if pair["status"] == "completed" else pair["status"]
              for key in ("expected_type", "prefix_typability")),
            str(clients["clients"]), f"{clients['completed']}/{clients['requested']}",
            " / ".join(ms(clients["latency"][f"p{p}_ns"]) for p in (50, 95)) if clients["completed"] else "",
            ms(clients["wall_ns"]),
        ]
        lines.append(f"| {' | '.join(cells)} |")
    lines += [
        "",
        "### Other operations in ms",
        "",
        "| Shape | Format | Holes | Exported type | Effect summary | Recursive edit | Imports |",
        "| --- | ---: | ---: | ---: | ---: | ---: | ---: |",
    ]
    for report in reports:
        cells = [report["shape"], outcome(report["format"], report["format_ns"]), outcome(report["holes"])]
        for key in ("exported_type", "semantic_summary", "recursive_component"):
            cells.append(outcome(report[key].get("edit", report[key])))
        cells.append(outcome(report["import_graph"]))
        lines.append(f"| {' | '.join(cells)} |")
    probes = [(report["shape"], key, probe) for report in reports for key, probe in report.items() if key.startswith("candidate_")]
    if probes:
        lines += [
            "", "## Deliberate candidate safety probes", "",
            "Each cancellation, zero-budget refusal and unpublished candidate discard is one deliberate probe. "
            "These outcomes are separate from workload-operation errors.", "",
            "| Shape | Probe | Outcome | Elapsed ns | Candidate created | Source preserved | Revision preserved |",
            "| --- | --- | --- | ---: | --- | --- | --- |",
        ]
        for shape, key, probe in probes:
            status = probe["outcome"]
            label = status["status"] + (f": {status['code']}" if "code" in status else "")
            created = str(status["candidate"]).lower() if "candidate" in status else "not reported"
            lines.append(f"| {shape} | {key} | {label} | {probe['elapsed_ns']} | {created} | {str(probe['source_preserved']).lower()} | {str(probe['revision_preserved']).lower()} |")
    return lines


def retained_scale_results(path: Path, run: dict, digest: str) -> int:
    root = path.parent
    identity_path = root / "retention-identity.json"
    identity = json.loads(identity_path.read_bytes())

    def retained(directory: Path, name: str, expected: dict) -> bytes:
        source = directory / name
        if Path(name).name != name or source.is_symlink() or not source.is_file():
            raise BenchError("retained scale evidence differs: " + name)
        data = source.read_bytes()
        if {"bytes": len(data), "sha256": hashlib.sha256(data).hexdigest()} != {key: expected[key] for key in ("bytes", "sha256")}:
            raise BenchError("retained scale evidence differs: " + name)
        return data

    if (run["revision"] != identity["sourceCommit"] or run["clean"] != identity["observedSourceClean"]
            or run["status"] != "measured" or identity["rustVerbose"].splitlines()[0] != run["rust"]):
        raise BenchError("retained scale source or tool identity differs")
    raw = {name: retained(root, name, expected) for name, expected in identity["rawFiles"].items()}
    if identity["rawFiles"][path.name]["sha256"] != digest:
        raise BenchError("retained scale record differs")
    build = identity["retainedBuildFiles"]
    for name, expected in build.items():
        retained(root / "retained-build", name, expected)
    if build["scale_bench"]["sha256"] != run["binarySha256"]:
        raise BenchError("retained scale harness differs")
    method = (root / "report-method-source.py").read_bytes()
    method_blob = hashlib.sha1(f"blob {len(method)}\0".encode() + method).hexdigest()
    if method_blob != identity["sourceBlobs"]["benchmarks/run.py"]:
        raise BenchError("retained scale report method differs")
    reports, shapes = [], set()
    for row in run["rows"]:
        shape = row["shape"]
        if not re.fullmatch(r"[a-zA-Z0-9_-]+", shape) or shape in shapes or row["exit"] != 0:
            raise BenchError("retained scale workload is incomplete or duplicated")
        shapes.add(shape)
        for stream in ("stdout", "stderr"):
            name = f"{shape}.{stream}"
            if identity["rawFiles"][name]["sha256"] != row[f"{stream}Sha256"]:
                raise BenchError("retained scale stream identity differs")
        report = json.loads(raw[f"{shape}.stdout"])
        if report["shape"] != shape or report["status"] != "measured":
            raise BenchError("retained scale workload identity differs")
        reports.append(scale_summary(report) | {"rawStdoutSha256": row["stdoutSha256"], "rawStderrSha256": row["stderrSha256"]})
    if not reports:
        raise BenchError("retained scale record has no workloads")
    observed = datetime.fromisoformat(identity["observedUtc"])
    if observed.utcoffset() is None:
        raise BenchError("retained scale observation has no timezone")
    summary = {
        "schema": "wizzy.compiler-scale-summary.v1", "sourceCommit": run["revision"], "sourceClean": run["clean"],
        "evidenceClass": "Rust compiler-service scale harness", "cpu": run["cpu"], "system": run["system"], "rust": run["rust"],
        "retainedDateUtc": observed.astimezone(timezone.utc).date().isoformat(), "exactStartRecorded": False, "exactEndRecorded": False,
        "initialOneMinuteLoad": run["initialLoad"][0], "recordSha256": digest, "harnessSha256": run["binarySha256"],
        "numericPassThreshold": False,
        "helperSha256": build["helper.py"]["sha256"], "launcherSha256": build["launcher.sh"]["sha256"],
        "reportMethodSourceSha256": hashlib.sha256(method).hexdigest(), "reportMethodGitBlob": method_blob,
        "rendererSha256": hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
        "rows": reports,
        "limits": [
            "One observation per cold operation and deliberate safety probe; repeated edit and query sample counts are reported per workload.",
            "Client threads query one serialized compiler-service session; client latency includes queuing.",
            "The load value is one observation taken before measurement.",
            "Peak RSS covers the entire benchmark process for each workload.",
            "The harness measures Rust compiler-service editor operations.",
            "The date identifies evidence retention; measurement durations are elapsed times.",
            "Workload-operation outcomes and deliberate candidate safety probes are reported separately.",
            "SHA-256 commitments identify the retained input and collector files.",
        ],
    }
    lines = [
        "# Compiler-service scale results", "",
        f"Rust compiler-service measurements at `{run['revision']}` cover editor operations on {run['cpu']} ({run['system']}, {run['rust']}).", "",
        "Generated by `benchmarks/run.py results` from the original retained record. Do not edit by hand.",
        f"Measurements retained on {summary['retainedDateUtc']} UTC; exact start and end times were not recorded.",
        f"The initial one-minute load was {summary['initialOneMinuteLoad']}; whole-run isolation was not measured.",
        "The [method](../README.md) describes sampling. The [JSON summary](RESULTS.json) contains the sanitized table inputs and sample counts.", "",
        f"Record SHA-256 `{digest}`. Harness SHA-256 `{summary['harnessSha256']}`.", "",
        *scale_results(reports), "",
        f"Report method: `benchmarks/run.py` at the measured revision, Git blob `{method_blob}`; SHA-256 `{summary['reportMethodSourceSha256']}`.",
        f"Helper SHA-256 `{summary['helperSha256']}`; launcher SHA-256 `{summary['launcherSha256']}`.",
        f"Results renderer SHA-256 `{summary['rendererSha256']}`.",
    ]
    target = HERE / "scale" / "RESULTS.md"
    target.with_suffix(".json").write_text(json.dumps(summary, indent=2, sort_keys=True) + "\n", encoding="utf-8", newline="\n")
    target.write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")
    print(f"wrote {target.relative_to(ROOT)} and {target.with_suffix('.json').relative_to(ROOT)}")
    return 0


def results(args: argparse.Namespace) -> int:
    record = Path(args.record).read_bytes()
    run = json.loads(record)
    digest = hashlib.sha256(record).hexdigest()
    if "suite" not in run:
        return retained_scale_results(Path(args.record), run, digest)
    if run["suite"] == "linked":
        return linked_results(run, digest)
    target = HERE / {"runtime": "runtime", "memory": "memory", "compiler": "scale"}[run["suite"]] / "RESULTS.md"
    when = time.strftime("%Y-%m-%d %H:%M UTC", time.gmtime(run["started_unix"]))
    lines = [
        f"# {run['suite'].capitalize()} results",
        "",
        f"Generated by `benchmarks/run.py results` from the run of `{run['commit']}`{'' if run['clean'] else ' (dirty tree)'}"
        f" on {run['host'].get('cpu_model', 'an unrecorded processor')} ({run['host']['platform']}, {run['toolchain']}), {when}. Do not edit by hand.",
        f"Timing was {run['time']}. The [method](../README.md) explains the workloads and sampling.",
        f"Record SHA-256 `{digest}`.",
        "",
    ]
    if run["suite"] == "memory":
        lines.extend(memory_results(run))
    else:
        if run["suite"] == "runtime" and run["time"].startswith("measured"):
            p = run["parameters"]
            lines += [
                f"VM and Rust times cover {p['processes']} processes with {p['warmups']} warmups "
                f"and {p['samples']} samples each. Startup uses {p['processes'] * p['samples']} fresh launches after one warmup.",
                "",
            ]
        if run["suite"] == "compiler":
            if run["time"].startswith("measured"):
                lines.extend(scale_results([row["report"] for row in run["rows"] if "report" in row]))
            lines += ["", "## Compiler counters", ""]
        lines += [
            "| Row | Instructions | Allocations | Retains | COW clones | Image bytes | Work | Time (ms, median and range) |",
            "| --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |",
        ]
        for row in run["rows"]:
            cells = [f"{row[key]:,}" if isinstance(row.get(key), int) else "" for key in ("instructions", "allocations", "retains", "cow_clones", "image_bytes", "work")]
            times = ", ".join(f"{party} {interval(m['ns'])}" for party, m in row.get("time", {}).items())
            note = row.get("skipped", times)
            if "user_instructions" in row:
                cells[0] = str(row["user_instructions"])
            lines.append(f"| {row['name']} | {' | '.join(cells)} | {note} |")
    target.write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")
    print(f"wrote {target.relative_to(ROOT)}")
    return 0


def linked_results(run: dict, digest: str) -> int:
    target = HERE / "LINKED_RESULTS.md"
    p = run["parameters"]
    when = time.strftime("%Y-%m-%d %H:%M UTC", time.gmtime(run["started_unix"]))
    compared = "reference" in run["binaries"]
    lines = [
        "# Linked native results",
        "",
        f"Workloads at `{run['commit']}`{'' if run['clean'] else ' (dirty tree)'}, {when}.",
        f"Timing was {run['time']} on {run['host']['cpu_model']} ({run['host']['platform']}), CPU {run['host']['cpu_affinity'][0]}.",
        f"Record SHA-256 `{digest}`.",
        "",
    ]
    for label, binary in run["binaries"].items():
        lines.append(f"- {label.capitalize()} compiler `{binary['version']}`, SHA-256 `{binary['sha256']}`.")
    lines += [
        "",
        f"Each of {p['processes']} groups used {p['warmups']} warmups and {p['samples']} timed launches per workload. "
        "Times include process launch. Each executable had to print the expected output on every launch.",
        "",
        "Times are medians and ranges in ms. The coefficient of variation is the population standard deviation "
        "divided by the mean across timed launches. See the [method](README.md).",
        "",
        "| Workload | Candidate ms | Coefficient of variation |" + (" Reference ms | Candidate change |" if compared else ""),
        "| --- | ---: | ---: |" + (" ---: | ---: |" if compared else ""),
    ]
    for row in run["rows"]:
        candidate = row["time"]["candidate"]["ns"]
        cells = [row["name"], interval(candidate), f"{candidate['cv']:.1%}"]
        if compared:
            cells += [interval(row["time"]["reference"]["ns"]), f"{row['comparison']['candidate_change_percent']:+.1f}%"]
        lines.append(f"| {' | '.join(cells)} |")
    target.write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")
    print(f"wrote {target.relative_to(ROOT)}")
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    commands = parser.add_subparsers(dest="command", required=True)
    for suite in ("runtime", "compiler", "memory", "linked"):
        one = commands.add_parser(suite, help=f"run the {suite} suite")
        one.set_defaults(run=record, suite=suite)
        one.add_argument("--out", type=Path, default=DEFAULT_OUT, help="record root, outside the tree")
        one.add_argument("--time", action="store_true", help="also time, when the host is quiet")
        one.add_argument("--any-load", action="store_true", help="with --time, time a host that is not quiet; the record says so")
        one.add_argument("--only", action="append", help="only this program (repeatable)")
        one.add_argument("--samples", type=int, default=7)
        one.add_argument("--warmups", type=int, default=2)
        one.add_argument("--processes", type=int, default=2)
        if suite == "linked":
            one.add_argument("--candidate", required=True, type=Path, help="staged candidate toolchain's wzi executable")
            one.add_argument("--reference-wzi", type=Path, help="staged reference toolchain's wzi executable")
            one.set_defaults(lines=None, go=None, no_build=True)
        else:
            one.add_argument("--lines", type=int, default=100_000, help="scale project size when timing")
            one.add_argument("--go", default=shutil.which("go"), help="the Go compiler for the memory suite's reference (default: go on PATH)")
            one.add_argument("--no-build", action="store_true", help="use the release binaries already built")
    one = commands.add_parser("compare", help="what moved between two runs of one suite")
    one.add_argument("a")
    one.add_argument("b")
    one.set_defaults(run=compare)
    one = commands.add_parser("results", help="write a suite's RESULTS.md from a run")
    one.add_argument("record")
    one.set_defaults(run=results)
    args = parser.parse_args(argv)
    try:
        return args.run(args)
    except BenchError as error:
        print(error, file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
