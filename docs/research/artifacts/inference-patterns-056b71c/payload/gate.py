import hashlib
import json
import re
import subprocess
import sys
import time
from pathlib import Path

root = Path.cwd()
evidence = root / "target/pattern-owner" / sys.argv[1]
evidence.mkdir(exist_ok=False)
paths = ["crates/wizc/src/check/infer.rs", "crates/wizc/src/check/infer_tests.rs", "crates/wizc/src/check/infer/walk.rs", "crates/wizc/src/check/infer/patterns.rs", "crates/wizc/src/check/infer/patterns/nominal.rs", "crates/wizc/src/check/infer/patterns/tests.rs"]
if (root / "crates/wizc/src/check/infer/patterns/alternatives.rs").exists():
    paths.append("crates/wizc/src/check/infer/patterns/alternatives.rs")
paths.extend(path.as_posix() for path in Path("crates/wizc/tests/fixtures/embedded/programs/pattern_owner").glob("*.wzi"))


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


record = {"head": subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip(), "sourceHashes": {name: digest(root / name) for name in paths}, "deletedSources": ["crates/wizc/src/check/infer/walk/patterns.rs"], "toolchain": subprocess.check_output(["rustc", "-Vv"], text=True), "commands": []}
for label, command in [
    ("fmt", ["cargo", "fmt", "--all"]),
    ("clippy", ["cargo", "clippy", "--all-targets", "--locked", "--", "-D", "warnings"]),
    ("tests", ["cargo", "test", "--locked"]),
]:
    print("Running " + " ".join(command), flush=True)
    started = time.monotonic()
    log = evidence / (label + ".log")
    with log.open("wb") as output:
        result = subprocess.run(command, stdout=output, stderr=subprocess.STDOUT)
    entry = {"argv": command, "exitCode": result.returncode, "seconds": time.monotonic() - started, "log": log.name, "logSha256": digest(log), "logBytes": log.stat().st_size}
    if label == "tests":
        summaries = re.findall(r"test result: \w+\. (\d+) passed; (\d+) failed; (\d+) ignored", log.read_text(encoding="utf-8"))
        entry["totals"] = dict(zip(("passed", "failed", "ignored"), (sum(int(row[index]) for row in summaries) for index in range(3))))
    record["commands"].append(entry)
    (evidence / "validation.json").write_text(json.dumps(record, indent=2) + "\n", encoding="utf-8", newline="\n")
    print(f"{label}: exit {result.returncode}", flush=True)
    if result.returncode:
        print(log.read_text(encoding="utf-8")[-7000:])
        raise SystemExit(result.returncode)
assert record["sourceHashes"] == {name: digest(root / name) for name in paths}, "source changed through gate"
record["sourceStable"] = True
for name in paths:
    target = evidence / "source" / name
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_bytes((root / name).read_bytes())
(evidence / "validation.json").write_text(json.dumps(record, indent=2) + "\n", encoding="utf-8", newline="\n")
print(json.dumps(record["commands"][-1]["totals"]), flush=True)
