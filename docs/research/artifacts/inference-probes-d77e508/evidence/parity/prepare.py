import hashlib
import json
import subprocess
from pathlib import Path

root = Path.cwd()
output = root / "target/pattern-owner"
base = "4304c3d8e593e76b7ab1c9238d0c062f1ed5cba8"
prefix = "crates/wizc/tests/fixtures/embedded/programs/"
paths = subprocess.check_output(["git", "ls-tree", "-r", "--name-only", base, "--", prefix], text=True).splitlines()
sources = {}


def module(name, path):
    raw = subprocess.check_output(["git", "show", f"{base}:{path}"])
    digest = hashlib.sha256(raw).hexdigest()
    sources[path] = digest
    return {"name": name, "path": path, "source": raw.decode("utf-8"), "sha256": digest}


cases = [{"id": path, "entry": 0, "modules": [module("main", path)]} for path in paths if path.endswith(".wzi")]
assert len(cases) == 951
graphs = []
for index in (2, 4, 5):
    graphs.append((f"sealed-{index}", 1, [("vault", "check/opaque_types_seal_construction-01.wzi"), ("main", f"check/opaque_types_seal_construction-0{index}.wzi")]))
graphs.extend([
    ("imported-type", 0, [("main", "imports/an_import_may_name_a_type-01.wzi"), ("lexer", "imports/an_import_may_name_a_type-02.wzi")]),
    ("ambiguous-imported-variants", 0, [("main", "imports/ambiguous_imported_variants_name_their_bindings-01.wzi"), ("alpha", "imports/ambiguous_imported_variants_name_their_bindings-02.wzi"), ("beta", "imports/ambiguous_imported_variants_name_their_bindings-03.wzi")]),
])
for name, entry, modules in graphs:
    cases.append({"id": "graphs/" + name, "entry": entry, "modules": [module(name, prefix + path) for name, path in modules]})
output.mkdir(parents=True, exist_ok=True)
(output / "inputs.json").write_text(json.dumps(cases, ensure_ascii=False, indent=2) + "\n", encoding="utf-8", newline="\n")
(output / "population.json").write_text(json.dumps({"baseCommit": base, "standalonePrograms": 951, "graphs": [case["id"] for case in cases if case["id"].startswith("graphs/")], "totalCases": len(cases), "committedSources": sources, "scope": "All complete ModuleTables, including prelude tables, plus syntax diagnostics for 951 standalone committed embedded programs and five explicit existing import/sealing graphs. Repeated identical tables are retained once and referenced by stable table index. No new known-failure input is part of the baseline population."}, indent=2) + "\n", encoding="utf-8", newline="\n")
print(f"Prepared {len(cases)} cases from {len(sources)} source files")
