"""Run compiler stress cases under a Linux address-space ceiling and check their output."""

import argparse
import json
import os
import resource
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
REPETITIONS = 2
CHECK = ["check", "main.wzi", "--format", "json"]
ENV = {
    **{key: value for key, value in os.environ.items() if key != "RUST_MIN_STACK"},
    "CARGO_TERM_COLOR": "never",
    "LC_ALL": "C",
    "NO_COLOR": "1",
    "TZ": "UTC",
}


def run(argv, cwd, timeout, address_space=None):
    def limits():
        resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
        if address_space:
            resource.setrlimit(resource.RLIMIT_AS, (address_space, address_space))

    started = time.monotonic()
    timed_out = False
    with tempfile.TemporaryFile() as log:
        child = subprocess.Popen(
            argv,
            cwd=cwd,
            env=ENV,
            stdin=subprocess.DEVNULL,
            stdout=log,
            stderr=subprocess.STDOUT,
            start_new_session=True,
            preexec_fn=limits,
        )
        while True:
            pid, status, usage = os.wait4(child.pid, os.WNOHANG)
            if pid:
                break
            if time.monotonic() - started > timeout:
                timed_out = True
                os.killpg(child.pid, signal.SIGKILL)
                _, status, usage = os.wait4(child.pid, 0)
                break
            time.sleep(0.02)
        try:
            os.killpg(child.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        log.seek(0)
        output = log.read()
    return {
        "exit": os.waitstatus_to_exitcode(status),
        "seconds": round(time.monotonic() - started, 2),
        "max_rss_kib": usage.ru_maxrss,
        "timed_out": timed_out,
        "output": output,
    }


def wide_project(root, modules, functions):
    root.mkdir()
    imports = []
    calls = []
    for m in range(modules):
        imports.append(f"import module{m:03} as m{m:03}")
        calls += [f"    let value{m:03} = m{m:03}.value()", f"    let _ = value{m:03}"]
        lines = ["pub fn value() -> Int {", "    step000(0)", "}", ""]
        for f in range(functions):
            body = "value + 1" if f + 1 == functions else f"step{f + 1:03}(value + 1)"
            lines += [f"fn step{f:03}(value: Int) -> Int {{", f"    {body}", "}", ""]
        (root / f"module{m:03}.wzi").write_text("\n".join(lines), encoding="utf-8")
    main = imports + ["", "fn main() {", *calls, "}", ""]
    (root / "main.wzi").write_text("\n".join(main), encoding="utf-8")


def type_growth(root, layers):
    root.mkdir()
    lines = ["fn main() {", "    let value000 = 1"]
    lines += [f"    let value{i:03} = [value{i - 1:03}]" for i in range(1, layers + 1)]
    lines += [f"    let _ = value{layers:03}", "}", ""]
    (root / "main.wzi").write_text("\n".join(lines), encoding="utf-8")


def has_diagnostic(document, code):
    return isinstance(document, list) and any(
        isinstance(item, dict) and item.get("code") == code for item in document
    )


def has_error(document, code):
    return isinstance(document, dict) and isinstance(document.get("error"), dict) and document["error"].get("code") == code


def workloads(root):
    wide, growth = root / "wide", root / "type-growth"
    wide_project(wide, 96, 48)
    type_growth(growth, 600)
    return [
        ("wide-import-and-call-graph", wide, CHECK, 0, lambda d: d == []),
        ("bounded-inferred-type-growth", growth, CHECK, 1, lambda d: has_diagnostic(d, "type-size-limit")),
        (
            "declared-work-budget-refusal",
            wide,
            [*CHECK, "--compiler-limits", '{"work":65536}'],
            1,
            lambda d: has_error(d, "compiler-budget-exceeded"),
        ),
    ]


def failure(runs, expected_exit, matches, address_space):
    if any(r["timed_out"] for r in runs):
        return "timed out"
    for r in runs:
        if r["exit"] != expected_exit:
            return f"exit {r['exit']}, expected {expected_exit}: {r['output'][:300].decode(errors='replace')}"
        if r["max_rss_kib"] * 1024 > address_space:
            return "peak memory exceeded the address-space limit"
        try:
            if not matches(json.loads(r["output"])):
                return "compiler output does not match the expectation"
        except ValueError:
            return "compiler output is not JSON"
    if any((r["exit"], r["output"]) != (runs[0]["exit"], runs[0]["output"]) for r in runs):
        return "output differs between runs"
    return None


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--wzi", type=Path, help="use an already built compiler")
    parser.add_argument("--address-space-mib", type=int, default=1024)
    parser.add_argument("--timeout-seconds", type=float, default=60.0)
    args = parser.parse_args()
    if sys.platform != "linux":
        sys.exit("the compiler memory gate requires Linux RLIMIT_AS")
    address_space = args.address_space_mib * 1024 * 1024

    out = ROOT / "target" / "compiler-memory-gate"
    shutil.rmtree(out, ignore_errors=True)
    out.mkdir(parents=True)
    report = {"status": "fail", "limits": {"address_space_bytes": address_space, "timeout_seconds": args.timeout_seconds}, "cases": []}

    if args.wzi:
        wzi = args.wzi.resolve()
    else:
        build = run(["cargo", "build", "--quiet", "--release", "--locked", "-p", "wzi"], ROOT, 900)
        if build["exit"] != 0 or build["timed_out"]:
            report["failure"] = f"compiler build failed: {build['output'][-300:].decode(errors='replace')}"
        wzi = Path(ENV.get("CARGO_TARGET_DIR", ROOT / "target")) / "release" / "wzi"
    if "failure" not in report and not wzi.is_file():
        report["failure"] = f"compiler not found: {wzi}"

    if "failure" not in report:
        with tempfile.TemporaryDirectory(prefix="wizzy-compiler-memory-") as directory:
            for name, cwd, argv, expected_exit, matches in workloads(Path(directory)):
                runs = [run([str(wzi), *argv], cwd, args.timeout_seconds, address_space) for _ in range(REPETITIONS)]
                reason = failure(runs, expected_exit, matches, address_space)
                case = {
                    "name": name,
                    "command": ["wzi", *argv],
                    "runs": [{k: r[k] for k in ("exit", "seconds", "max_rss_kib")} for r in runs],
                    "status": "fail" if reason else "pass",
                }
                if reason:
                    case["failure"] = reason
                report["cases"].append(case)
        if all(case["status"] == "pass" for case in report["cases"]):
            report["status"] = "pass"
        else:
            report["failure"] = "one or more cases failed"

    (out / "execution.json").write_text(json.dumps(report, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    if report["status"] != "pass":
        sys.exit(f"compiler memory gate failed: {report['failure']}")


if __name__ == "__main__":
    main()
