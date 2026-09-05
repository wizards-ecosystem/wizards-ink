import hashlib
import json
from pathlib import Path

root = Path.cwd() / "target/pattern-owner"
before = json.loads((root / "before.json").read_bytes())
after = json.loads((root / "repaired.json").read_bytes())
changed = []
for left, right in zip(before["cases"], after["cases"], strict=True):
    assert left["id"] == right["id"]
    assert left["syntaxDiagnostics"] == right["syntaxDiagnostics"]
    l_tables = [before["tables"][index] for index in left["tables"]]
    r_tables = [after["tables"][index] for index in right["tables"]]
    differences = []
    for index, (l_table, r_table) in enumerate(zip(l_tables, r_tables, strict=True)):
        fields = [key for key in l_table if l_table[key] != r_table[key]]
        if fields:
            differences.append({"module": index, "fields": fields, "beforeDiagnostics": l_table["diagnostics"], "afterDiagnostics": r_table["diagnostics"]})
    if differences:
        changed.append({"id": left["id"], "differences": differences})
record = {
    "population": len(before["cases"]),
    "identicalCases": len(before["cases"]) - len(changed),
    "changedCases": changed,
    "beforeSha256": hashlib.sha256((root / "before.json").read_bytes()).hexdigest(),
    "afterSha256": hashlib.sha256((root / "repaired.json").read_bytes()).hexdigest(),
    "explanation": "The existing mismatched-name fixture gains the previously missing name diagnostic. No other table field or syntax diagnostic changes. New omission/nested acceptance regressions were exercised only after the repair; they are outside the frozen baseline population.",
    "filenameScope": "The harness retains original fixture paths as logical filenames. project::check_modules reports noncanonical fixture basenames consistently on both sides; these are preserved in the complete snapshots and do not skip body checking.",
}
assert len(changed) == 1
assert changed[0]["id"].endswith("check/or_patterns_bind_consistently-02.wzi")
assert changed[0]["differences"][0]["fields"] == ["diagnostics"]
(root / "semantic-delta.json").write_text(json.dumps(record, indent=2, ensure_ascii=False) + "\n", encoding="utf-8", newline="\n")
print(f"{record['identicalCases']}/956 complete cases unchanged; one expected diagnostic addition")
