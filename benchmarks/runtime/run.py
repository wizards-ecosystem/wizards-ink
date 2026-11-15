"""Runs the runtime benchmark suite and writes one record outside the tree (see README.md)."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import platform
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
ZSTD_SOURCES = ROOT / "crates/wizc/tests/fixtures/native/zstd/lib"
EXE = ".exe" if os.name == "nt" else ""

# name, wizzy files (first is main), Rust baseline, needs the zstd library
WORKLOADS = [
    ("json", ["json.wzi"], "json", False),
    ("strings", ["strings.wzi"], "strings", False),
    ("maps", ["maps.wzi"], "maps", False),
    ("interfaces", ["interfaces.wzi"], "interfaces", False),
    ("channels", ["channels.wzi"], "channels", False),
    ("graph", ["graph.wzi"], "graph", False),
    ("http", ["http.wzi"], None, False),
    ("crawl", ["crawl.wzi"], None, False),
    ("zstd_control", ["zstd_control.wzi"], "zstd_control", False),
    ("zstd_pure", ["zstd_pure.wzi"], "zstd_pure", False),
    ("zstd_binding", ["zstd_binding.wzi", "zstd_errors.wzi"], None, True),
]


def load_average() -> tuple[float, float, float] | None:
    return os.getloadavg() if hasattr(os, "getloadavg") else None


def capture(command: list[str]) -> str:
    return subprocess.run(command, capture_output=True, text=True, check=True).stdout.strip()


def build_zstd(directory: Path) -> tuple[Path | None, str | None]:
    if sys.platform != "linux":
        return None, f"native binding fixtures are built on Linux only, this host is {sys.platform}"
    if shutil.which("cc") is None:
        return None, "no C compiler named `cc`"
    sources = [
        str(path)
        for part in ("common", "compress", "decompress")
        for path in sorted((ZSTD_SOURCES / part).glob("*.c"))
    ]
    includes = [f"-I{ZSTD_SOURCES / part}" for part in ("common", "compress", "decompress", ".")]
    library = directory / "libzstd.so"
    command = ["cc", "-shared", "-fPIC", "-w", "-O2", "-DZSTD_DISABLE_ASM", "-DXXH_NAMESPACE=ZSTD_"]
    subprocess.run([*command, *includes, *sources, "-o", str(library)], check=True)
    return library, None


def execute(binary: Path, mode: str, arguments: list[str], args: argparse.Namespace) -> dict:
    command = [str(binary), mode, *arguments, "--warmups", str(args.warmups), "--samples", str(args.samples)]
    return json.loads(capture(command))


def summarize(runs: list[dict]) -> dict:
    medians = [statistics.median(run["samples_ns"]) for run in runs]
    samples = [sample for run in runs for sample in run["samples_ns"]]
    mean = statistics.fmean(medians)
    return {
        "median_ns": statistics.median(samples),
        "min_ns": min(samples),
        "max_ns": max(samples),
        "process_medians_ns": medians,
        "between_process_noise": (max(medians) - min(medians)) / mean,
        "peak_rss": max(run["peak_rss"] for run in runs) if runs[0]["peak_rss"] is not None else None,
        "peak_rss_before_samples": (
            max(run["peak_rss_before_samples"] for run in runs)
            if runs[0]["peak_rss_before_samples"] is not None
            else None
        ),
        "checksums": sorted({run["checksum"] for run in runs}),
        "detail": runs[0]["detail"],
        "latency_ms": [
            {key: int(value) for key, value in (part.split("=") for part in line.split())}
            for run in runs
            for line in run["latency"]
        ],
    }


def measure_rows(args: argparse.Namespace, bench: Path, library: Path | None, reason: str | None) -> list[dict]:
    rows = []
    for name, files, baseline, needs_library in WORKLOADS:
        if args.only and name not in args.only:
            continue
        row: dict = {"workload": name, "load_before": load_average()}
        if needs_library and library is None:
            row["skipped"] = reason
            rows.append(row)
            continue
        vm_arguments = [str(HERE / file) for file in files]
        if needs_library:
            vm_arguments += ["--library", f"libzstd={library}"]
        vm_runs, rust_runs = [], []
        for process in range(args.processes):
            if baseline is not None and process % 2 == 1:
                rust_runs.append(execute(bench, "rust", [baseline], args))
            vm_runs.append(execute(bench, "vm", vm_arguments, args))
            if baseline is not None and process % 2 == 0:
                rust_runs.append(execute(bench, "rust", [baseline], args))
        row["vm"] = summarize(vm_runs)
        row["vm"]["setup_ns"] = vm_runs[0]["setup"]
        if rust_runs:
            row["rust"] = summarize(rust_runs)
            row["vm_over_rust"] = row["vm"]["median_ns"] / row["rust"]["median_ns"]
        row["checksums_match"] = len({c for part in ("vm", "rust") if part in row for c in row[part]["checksums"]}) == 1
        row["load_after"] = load_average()
        rows.append(row)
        print(describe(row), flush=True)
    return rows


def describe(row: dict) -> str:
    if "skipped" in row:
        return f"{row['workload']:<14} skipped: {row['skipped']}"
    vm = row["vm"]
    text = f"{row['workload']:<14} vm {vm['median_ns'] / 1e6:10.2f} ms  noise {vm['between_process_noise']:6.1%}"
    if "rust" in row:
        text += f"  rust {row['rust']['median_ns'] / 1e6:9.3f} ms  vm/rust {row['vm_over_rust']:8.1f}x"
    if vm["latency_ms"]:
        median = statistics.median(sample["median_ms"] for sample in vm["latency_ms"])
        text += f"  latency median {median} ms p99 {max(sample['p99_ms'] for sample in vm['latency_ms'])} ms"
    if vm["peak_rss"] is not None:
        text += f"  rss {vm['peak_rss'] / 2**20:7.1f} MiB"
    if not row["checksums_match"]:
        text += "  CHECKSUM MISMATCH"
    return text


def startup(args: argparse.Namespace, wzi: Path) -> dict:
    hello = ROOT / "examples/v0.1/hello.wzi"
    times = []
    for attempt in range(args.startup_runs + 1):
        begin = time.perf_counter_ns()
        subprocess.run([str(wzi), "run", str(hello)], stdout=subprocess.DEVNULL, check=True)
        if attempt:
            times.append(time.perf_counter_ns() - begin)
    return {"program": "examples/v0.1/hello.wzi", "runs": len(times), "median_ns": statistics.median(times), "min_ns": min(times), "max_ns": max(times)}


def cpu_model() -> str | None:
    try:
        for line in Path("/proc/cpuinfo").read_text().splitlines():
            if line.startswith("model name"):
                return line.split(":", 1)[1].strip()
    except OSError:
        pass
    return platform.processor() or None


def file_record(path: Path) -> dict:
    return {"bytes": path.stat().st_size, "sha256": hashlib.sha256(path.read_bytes()).hexdigest()}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True, help="record path, outside the repository")
    parser.add_argument("--target-dir", type=Path, default=ROOT / "target/release")
    parser.add_argument("--warmups", type=int, default=2)
    parser.add_argument("--samples", type=int, default=7)
    parser.add_argument("--processes", type=int, default=2)
    parser.add_argument("--startup-runs", type=int, default=15)
    parser.add_argument("--only", action="append", help="measure only this workload (repeatable)")
    args = parser.parse_args()
    if args.processes < 2:
        parser.error("--processes must be at least 2: the noise floor is the difference between processes")
    out = args.out.resolve()
    if ROOT in out.parents:
        parser.error("raw records are retained outside the tree")
    wzi = args.target_dir / f"wzi{EXE}"
    bench = args.target_dir / f"examples/runtime_bench{EXE}"
    for binary in (wzi, bench):
        if not binary.exists():
            parser.error(f"{binary} is missing: cargo build --release -p wzi && cargo build --release -p wizc --example runtime_bench")

    started = time.time()
    with tempfile.TemporaryDirectory() as scratch:
        library, reason = build_zstd(Path(scratch))
        rows = measure_rows(args, bench, library, reason)
        hello = startup(args, wzi)
    print(f"startup        wzi run hello: median {hello['median_ns'] / 1e6:.1f} ms, min {hello['min_ns'] / 1e6:.1f} ms")

    measured = [row for row in rows if "vm" in row]
    record = {
        "schema": 1,
        "started_unix": started,
        "finished_unix": time.time(),
        "host": {
            "platform": platform.platform(),
            "machine": platform.machine(),
            "cpu": cpu_model(),
            "logical_cpus": os.cpu_count(),
            "load_average_at_start": rows[0]["load_before"] if rows else None,
            "load_average_at_end": load_average(),
        },
        "repository": {
            "commit": capture(["git", "-C", str(ROOT), "rev-parse", "HEAD"]),
            "clean": not capture(["git", "-C", str(ROOT), "status", "--porcelain"]),
        },
        "toolchain": {"rustc": capture(["rustc", "--version"]), "cc": capture(["cc", "--version"]).splitlines()[0] if shutil.which("cc") else None},
        "parameters": {"warmups": args.warmups, "samples": args.samples, "processes": args.processes, "startup_runs": args.startup_runs},
        "noise_floor": max((row["vm"]["between_process_noise"] for row in measured), default=None),
        "rows": rows,
        "startup": hello,
        "binaries": {"wzi": file_record(wzi), "runtime_bench": file_record(bench)},
    }
    out.write_text(json.dumps(record, indent=1) + "\n")
    print(f"wzi {record['binaries']['wzi']['bytes'] / 2**20:.1f} MiB; noise floor {record['noise_floor']:.1%}; record {out}")
    return 0 if all(row.get("checksums_match", True) for row in rows) else 1


if __name__ == "__main__":
    sys.exit(main())
