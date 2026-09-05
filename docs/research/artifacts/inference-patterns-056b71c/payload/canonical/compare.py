import hashlib
import json
from pathlib import Path

root = Path(__file__).resolve().parent

def read(name):
    return json.loads((root / name).read_bytes())

def digest(name):
    return hashlib.sha256((root / name).read_bytes()).hexdigest()

before = read("before.json")
phase1 = read("phase1.json")
final = read("final.json")
assert (root / "before.json").read_bytes() == (root / "phase1.json").read_bytes()
changed = []
for left, right in zip(before["cases"], final["cases"], strict=True):
    assert left["id"] == right["id"]
    assert left["syntaxDiagnostics"] == right["syntaxDiagnostics"]
    differences = []
    for index, (left_id, right_id) in enumerate(zip(left["tables"], right["tables"], strict=True)):
        left_table = before["tables"][left_id]
        right_table = final["tables"][right_id]
        assert left_table.keys() == right_table.keys()
        fields = [key for key in left_table if left_table[key] != right_table[key]]
        if fields:
            differences.append({"module": index, "fields": fields, "beforeDiagnostics": left_table["diagnostics"], "afterDiagnostics": right_table["diagnostics"]})
    if differences:
        changed.append({"id": left["id"], "differences": differences})
assert len(changed) == 1
assert changed[0]["id"] == "crates/wizc/tests/fixtures/embedded/programs/check/or_patterns_bind_consistently-02.wzi"
assert len(changed[0]["differences"]) == 1
change = changed[0]["differences"][0]
assert change["module"] == 0 and change["fields"] == ["diagnostics"]
expected = {"code": "or-pattern-bindings", "fixits": [], "labels": [], "message": "`n` is not bound by every alternative of this or-pattern", "severity": "error", "span": {"end": 93, "start": 89}}
assert change["afterDiagnostics"] == [change["beforeDiagnostics"][0], expected, *change["beforeDiagnostics"][1:]]
legacy = json.loads((root.parent / "phase1.json").read_bytes())
removed = 0
for left, right in zip(legacy["cases"], phase1["cases"], strict=True):
    assert left["id"] == right["id"] and left["syntaxDiagnostics"] == right["syntaxDiagnostics"]
    for left_id, right_id in zip(left["tables"], right["tables"], strict=True):
        old = legacy["tables"][left_id]
        new = phase1["tables"][right_id]
        for key in old:
            if key == "diagnostics":
                canonical = [diagnostic for diagnostic in old[key] if not (diagnostic["code"] == "noncanonical-name" and diagnostic["message"].endswith("is not a canonical module filename (snake_case)"))]
                assert new[key] == canonical
                removed += len(old[key]) - len(canonical)
            else:
                assert old[key] == new[key]
record = {"cases": len(before["cases"]), "extractionIdenticalCases": len(before["cases"]), "repairIdenticalCases": len(before["cases"]) - len(changed), "changedCases": changed, "removedUnrelatedFilenameDiagnostics": removed, "payloads": {name: {"sha256": digest(name), "bytes": (root / name).stat().st_size} for name in ("before.json", "phase1.json", "final.json")}, "scope": "All ModuleTables fields, exhaustive BodyInfo and ClosureInfo, all module and prelude tables, and syntax diagnostics. Each standalone module is main.wzi; graph paths match declared module names. Source bytes and provenance are retained separately. New regression inputs were run only after repair and are outside this frozen population."}
assert record["cases"] == 956 and removed == 962
(root / "comparison.json").write_text(json.dumps(record, ensure_ascii=False, indent=2) + "\n", encoding="utf-8", newline="\n")
print(json.dumps({key: value for key, value in record.items() if key != "changedCases"}), flush=True)
