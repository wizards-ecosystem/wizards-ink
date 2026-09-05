import hashlib
import json
import re
import subprocess
from pathlib import Path

root = Path.cwd()
output = root / "target/hole-fit-parity"
base = "1c23e98b3729a5fd8c2f6cec34758ba69c297fe4"
programs = subprocess.check_output([
    "git", "ls-tree", "-r", "--name-only", base, "--", "crates/wizc/tests/fixtures/embedded/programs",
], text=True).splitlines()
cases = []
sources = {}
for path in sorted(root / name for name in programs if name.endswith(".wzi")):
    name = path.relative_to(root).as_posix()
    raw = path.read_bytes()
    sources[name] = hashlib.sha256(raw).hexdigest()
    cases.append({"id": name, "source": raw.decode("utf-8"), "positions": []})

cursor = next(case for case in cases if case["id"].endswith("holes/the_cursor_is_a_hole_even_where_none_is_written-01.wzi"))
for needle in ("let n: Int = ", "let who = greet("):
    character = cursor["source"].index(needle) + len(needle)
    cursor["positions"].append({"label": needle, "offset": len(cursor["source"][:character].encode("utf-8"))})

path = root / "crates/wizc/tests/fixtures/embedded/layout-inputs/holes/context_answers_where_no_hole_is_written-01.wzi"
raw = path.read_bytes()
source = raw.decode("utf-8")
name = path.relative_to(root).as_posix()
sources[name] = hashlib.sha256(raw).hexdigest()
character = re.search(r"-> User \{\r?\n    ", source).end()
cases.append({"id": name, "source": source, "positions": [
    {"label": "empty function body", "offset": len(source[:character].encode("utf-8"))},
    {"label": "outside value position", "offset": 0},
]})

parameters = ", ".join(f"exact{index:02}: Int" for index in reversed(range(25)))
cases.append({"id": "generated/ranking-cap", "source": f"fn pick({parameters}) -> Int {{ ??? }}\nfn main() {{}}\n", "positions": []})
cases.append({"id": "generated/refinement-arity", "source": """fn make_zero() -> Int { 0 }
fn make_one(value: Int) -> Int { value }
fn make_two(left: Int, right: Int) -> Int { left + right }
fn make_three(first: Int, second: Int, third: Int) -> Int { first + second + third }
fn pick(fallback: Int) -> Int { ??? }
fn main() {}
""", "positions": []})

for case in cases:
    case["sourceSha256"] = hashlib.sha256(case["source"].encode("utf-8")).hexdigest()
output.mkdir(parents=True, exist_ok=True)
(output / "inputs.json").write_text(json.dumps(cases, ensure_ascii=False, indent=2) + "\n", encoding="utf-8", newline="\n")
(output / "population.json").write_text(json.dumps({
    "baseCommit": "1c23e98b3729a5fd8c2f6cec34758ba69c297fe4",
    "scope": "Each committed embedded/programs .wzi is checked alone with the prelude; one committed layout fixture and two generated ranking cases are added. Every resulting written hole receives holes/fits/context_for queries; four explicit cursor positions receive fits/context_for queries.",
    "limits": "No project-graph population, timing claim, runtime execution, or historical ModuleTables-population equivalence is claimed.",
    "cases": len(cases), "committedSources": sources,
    "generatedSources": {case["id"]: case["sourceSha256"] for case in cases if case["id"].startswith("generated/")},
}, indent=2) + "\n", encoding="utf-8", newline="\n")
print(f"Prepared {len(cases)} query cases and {len(sources)} committed source hashes")
