import hashlib
import json
import re
import subprocess
import time
from pathlib import Path

root = Path.cwd()
evidence = root / "target/hole-fit-parity"
files = [
    "crates/wizc/src/api.rs", "crates/wizc/src/check/mod.rs",
    "crates/wizc/src/check/hole_fits.rs", "crates/wizc/src/check/hole_fits/tests.rs",
    "crates/wizc/tests/holes.rs",
    "crates/wizc/tests/fixtures/embedded/templates/holes/ranked_value_cap-01.wzi",
    "crates/wizc/tests/fixtures/embedded/programs/holes/refinement_arity-01.wzi",
]

def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()

before = (evidence / "before.jsonl").read_bytes()
after = (evidence / "after.jsonl").read_bytes()
assert before == after, "query outputs changed"
rows = [json.loads(line) for line in before.splitlines()]
queries = [query for row in rows for query in row["queries"]]
record = {
    "baseCommit": subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip(),
    "toolchain": subprocess.check_output(["rustc", "-Vv"], text=True),
    "sourceHashes": {name: digest(root / name) for name in files},
    "parity": {
        "equal": True, "sha256": hashlib.sha256(before).hexdigest(), "bytes": len(before),
        "cases": len(rows), "casesWithHoles": sum(bool(row["holes"]) for row in rows),
        "writtenHoles": sum(len(row["holes"]) for row in rows),
        "cursorQueries": sum(query["origin"] == "cursor" for query in queries),
        "answeredCursorQueries": sum(query["origin"] == "cursor" and query["fits"] is not None for query in queries),
        "harnessSha256": digest(evidence / "harness.rs"), "inputsSha256": digest(evidence / "inputs.json"),
        "beforeSourceSha256": digest(evidence / "before-source.json"),
        "populationSha256": digest(evidence / "population.json"),
    },
    "commands": [],
    "focusedEvidence": {"record": "focused.json", "sha256": digest(evidence / "focused.json")},
    "priorAttempts": [
        {"record": "attempt-1/validation.json", "sha256": digest(evidence / "attempt-1/validation.json"),
         "disposition": "The first full test gate rejected two new inline Wizzy programs. They were moved into classified fixtures; no compiler semantic change was needed."},
        {"record": "attempt-2-2026-09-05-before-prefilter/validation.json",
         "sha256": digest(evidence / "attempt-2-2026-09-05-before-prefilter/validation.json"),
         "disposition": "The completed first ownership implementation passed query parity and all gates. Independent review identified extra lookup and cloning for rejected candidates; a shared checker selection predicate restores the previous lookup skip order."},
    ],
    "costLimits": "The API consults the checker-owned name/effect predicate before lookup_ty. consider reuses that predicate defensively, so admitted candidates incur the same cheap predicate twice. Rejected candidates avoid type lookup and cloning as before. No performance parity or benchmark claim is made.",
    "limits": "Windows GNU evidence only. Query cases are 950 standalone embedded programs with the prelude, one layout fixture and two generated ranking fixtures; four cursor positions are explicit. No project-graph parity, historical 947-population equivalence or performance claim.",
}
for name, command in [
    ("fmt", ["cargo", "fmt", "--all"]),
    ("clippy", ["cargo", "clippy", "--all-targets", "--locked", "--", "-D", "warnings"]),
    ("test", ["cargo", "test", "--locked"]),
]:
    print("Running " + " ".join(command), flush=True)
    path = evidence / f"{name}.log"
    started = time.monotonic()
    with path.open("wb") as output:
        result = subprocess.run(command, stdout=output, stderr=subprocess.STDOUT)
    entry = {"argv": command, "exitCode": result.returncode, "seconds": time.monotonic() - started,
             "log": path.name, "sha256": digest(path), "bytes": path.stat().st_size}
    if name == "test":
        summaries = re.findall(r"test result: \w+\. (\d+) passed; (\d+) failed; (\d+) ignored", path.read_text(encoding="utf-8"))
        entry["totals"] = dict(zip(("passed", "failed", "ignored"), (sum(int(row[index]) for row in summaries) for index in range(3))))
    record["commands"].append(entry)
    (evidence / "validation.json").write_text(json.dumps(record, indent=2) + "\n", encoding="utf-8", newline="\n")
    print(f"{name}: exit {result.returncode}, {path.stat().st_size} retained log bytes", flush=True)
    if result.returncode:
        print(path.read_text(encoding="utf-8")[-6000:], flush=True)
        raise SystemExit(result.returncode)
assert record["sourceHashes"] == {name: digest(root / name) for name in files}, "source changed during gates"
record["sourceStableThroughGate"] = True
(evidence / "validation.json").write_text(json.dumps(record, indent=2) + "\n", encoding="utf-8", newline="\n")
print(json.dumps(record["commands"][-1]["totals"]), flush=True)
