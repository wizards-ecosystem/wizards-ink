"""WZAUDIT: repeated process benchmarks and explicitly selected concurrency measurements."""
import argparse
import json
from pathlib import Path
import statistics
import sys

from evidence import DEFAULT_WZI, REPO, SUITE, compiler_identity, executable, markdown, provenance, run, sha256, stamp, successful, tree_identity, write_json

CONCURRENCY = ("chunked_sum", "chunked_sum_deterministic", "merge_sort", "nqueens", "pipeline_running_max", "word_count")


def parse_bench(output):
    lines = [line.split() for line in output.splitlines() if line.startswith("bench ")]
    if len(lines) != 1 or len(lines[0]) < 5:
        raise ValueError("expected exactly one complete bench line")
    _, name, *tokens = lines[0]
    metrics = {}
    for token in tokens:
        key, separator, value = token.partition("=")
        if not separator or not key or not value or key in metrics:
            raise ValueError("benchmark fields must be unique key=value tokens")
        if key.endswith("_ms"):
            if not value.isdigit():
                raise ValueError("millisecond timings must be nonnegative integers")
            metrics[key] = int(value)
        else:
            metrics[key] = value
    if not {"seq_ms", "conc_ms", "same"} <= metrics.keys() or metrics["same"] not in ("true", "false"):
        raise ValueError("benchmark line requires seq_ms, conc_ms and boolean same")
    return {"name": name, "metrics": metrics}


def distribution(values):
    return {"samples": values, "median": statistics.median(values), "min": min(values), "max": max(values)}


def bench(wzi, path, runs, timeout, warmups=1):
    source = sha256(path)
    attempts = []
    for index in range(warmups + runs):
        result = run([wzi, "run", path], timeout)
        result["warmup"] = index < warmups
        try:
            result["measurement"] = parse_bench(result["stdout"])
        except ValueError as error:
            result["protocol_error"] = str(error)
        attempts.append(result)
    record = {"file": path.name, "source_sha256": source, "attempts": attempts, "runs": runs, "warmups": warmups,
              "measurement": "program-reported SystemTime milliseconds; fixed sequential-then-concurrent order", "outcome": "invalid-samples"}
    record["source_stable"] = source == sha256(path)
    if not record["source_stable"] or any(not successful(row) or row.get("protocol_error") for row in attempts):
        return record
    first = attempts[0]["measurement"]
    fields = first["metrics"].keys()
    if any(row["measurement"]["name"] != first["name"] or row["measurement"]["metrics"].keys() != fields for row in attempts):
        record["outcome"] = "inconsistent-protocol"
        return record
    constants = {key: value for key, value in first["metrics"].items() if not key.endswith("_ms")}
    if any({key: value for key, value in row["measurement"]["metrics"].items() if not key.endswith("_ms")} != constants for row in attempts):
        record["outcome"] = "inconsistent-workload"
        return record
    if any(row["measurement"]["metrics"]["same"] != "true" for row in attempts):
        record["outcome"] = "mismatch"
        return record
    samples = [row for row in attempts if not row["warmup"]]
    record["name"] = first["name"]
    record["timings_ms"] = {key: distribution([row["measurement"]["metrics"][key] for row in samples]) for key in fields if key.endswith("_ms")}
    record["process_seconds"] = distribution([row["seconds"] for row in samples])
    if any(row["measurement"]["metrics"]["seq_ms"] == 0 for row in samples):
        record["outcome"] = "timer-resolution"
    else:
        record["paired_overhead"] = distribution([row["measurement"]["metrics"]["conc_ms"] / row["measurement"]["metrics"]["seq_ms"] for row in samples])
        record["outcome"] = "ok"
    return record


def tool(command):
    try:
        path = executable(command)
    except ValueError as error:
        return {"available": False, "error": str(error)}
    version = run([path, "version" if Path(path).stem == "go" else "--version"], 30)
    return {"available": successful(version), "path": path, "sha256": sha256(path), "version": version}


def algorithm(path, tools, runs, warmups, timeout):
    sources = {name: path / ("main." + extension) for name, extension in (("wzi", "wzi"), ("python", "py"), ("node", "js"), ("go", "go"))}
    record = {"case": path.name, "languages": {}, "outcome": "incomplete", "workload_review": "output agreement does not establish equivalent implementation work"}
    for name, runtime in tools.items():
        source = sources[name]
        entry = {"source_sha256": sha256(source) if source.is_file() else None, "attempts": []}
        record["languages"][name] = entry
        if not source.is_file() or not runtime["available"]:
            entry["outcome"] = "unavailable"
            continue
        if name == "go":
            output = REPO / "target" / "audit-bench" / (path.name + "-" + entry["source_sha256"][:16] + (".exe" if sys.platform == "win32" else ""))
            output.parent.mkdir(parents=True, exist_ok=True)
            entry["build"] = run([runtime["path"], "build", "-o", output, source], timeout)
            if not successful(entry["build"]):
                entry["outcome"] = "build-failed"
                continue
            entry["executable_sha256"] = sha256(output)
            command = [output]
        else:
            command = [runtime["path"], *( ["run"] if name == "wzi" else [] ), source]
        for index in range(warmups + runs):
            result = run(command, timeout)
            result["warmup"] = index < warmups
            entry["attempts"].append(result)
        entry["source_stable"] = sha256(source) == entry["source_sha256"]
        entry["executable_stable"] = name != "go" or sha256(output) == entry["executable_sha256"]
        attempts = entry["attempts"]
        outputs = [row["stdout"].replace("\r\n", "\n") for row in attempts]
        if not entry["source_stable"] or not entry["executable_stable"] or any(not successful(row) for row in attempts):
            entry["outcome"] = "invalid-samples"
        elif not outputs[0].strip() or any(output != outputs[0] for output in outputs):
            entry["outcome"] = "unstable-output"
        else:
            entry["outcome"] = "ok"
            entry["output"] = outputs[0]
            entry["process_seconds"] = distribution([row["seconds"] for row in attempts if not row["warmup"]])
    entries = list(record["languages"].values())
    if len(entries) >= 2 and all(entry["outcome"] == "ok" for entry in entries):
        record["outcome"] = "outputs-agree" if all(entry["output"] == entries[0]["output"] for entry in entries) else "output-mismatch"
    return record


def summarize(payload):
    lines = ["<!-- WZAUDIT: generated benchmark evidence. -->", "", f"# Benchmark {payload['stamp']}", "",
             "Process timings include startup, parsing, checking, compilation and execution. Go build time is recorded separately.",
             "Concurrency timings are self-reported and retain the original fixed execution order; they are not a parallel speedup claim.", "",
             "| Case | Outcome |", "| --- | --- |"]
    for record in payload["records"]:
        lines.append(f"| {markdown(record.get('case', record.get('file')))} | {record['outcome']} |")
    return "\n".join(lines) + "\n"


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--mode", choices=("algorithms", "concurrency"), default="algorithms")
    parser.add_argument("--runs", type=int, default=5)
    parser.add_argument("--warmups", type=int, default=1)
    parser.add_argument("--filter", default="")
    parser.add_argument("--wzi", default=str(DEFAULT_WZI))
    parser.add_argument("--build", action="store_true")
    parser.add_argument("--timeout", type=float, default=300)
    parser.add_argument("--output", type=Path)
    parser.add_argument("--no-write", action="store_true")
    args = parser.parse_args(argv)
    if args.runs < 1 or args.warmups < 0 or args.timeout <= 0:
        parser.error("runs and timeout must be positive; warmups must be nonnegative")
    identity = provenance(args.wzi, args.build)
    wzi = identity["binary"]["path"]
    payload = {"tag": "WZAUDIT", "schema": 2, "stamp": stamp(), "mode": args.mode, "provenance": identity,
               "harness": tree_identity(Path(__file__).parent.glob("*.py")), "runs": args.runs, "warmups": args.warmups,
               "timeout": args.timeout, "records": [], "complete": False}
    output = args.output or SUITE / "results" / ("bench-" + payload["stamp"] + ".json")
    if output.exists() or output.with_suffix(".md").exists():
        parser.error("output already exists; choose a new record path")
    if args.mode == "concurrency":
        files = [SUITE / "probes" / f"conc_{name}.wzi" for name in CONCURRENCY if args.filter in name]
    else:
        files = [path for path in sorted((SUITE / "bench").iterdir()) if path.is_dir() and args.filter in path.name]
        payload["tools"] = {"wzi": dict(identity["binary"], available=True), "python": tool(sys.executable), "node": tool("node"), "go": tool("go")}
    if not files:
        parser.error("selection contains no benchmarks")
    for path in files:
        record = bench(wzi, path, args.runs, args.timeout, args.warmups) if args.mode == "concurrency" else algorithm(path, payload["tools"], args.runs, args.warmups, args.timeout)
        payload["records"].append(record)
        if not args.no_write:
            write_json(output, payload)
        print(f"{record['outcome']:>22}  {path.name}")
    payload["binary_stable"] = sha256(wzi) == identity["binary"]["sha256"]
    payload["compiler_inputs_stable"] = compiler_identity()["sha256"] == identity["compiler_inputs"]["sha256"]
    payload["tools_stable"] = all(not runtime["available"] or sha256(runtime["path"]) == runtime["sha256"] for runtime in payload.get("tools", {}).values())
    payload["complete"] = True
    summary = summarize(payload)
    if args.no_write:
        print(summary)
    else:
        write_json(output, payload)
        output.with_suffix(".md").write_text(summary, encoding="utf-8", newline="\n")
    return 0 if payload["binary_stable"] and payload["compiler_inputs_stable"] and payload["tools_stable"] and all(record["outcome"] in ("ok", "outputs-agree") for record in payload["records"]) else 1


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError) as error:
        print(f"benchmark harness: {error}", file=sys.stderr)
        sys.exit(2)
