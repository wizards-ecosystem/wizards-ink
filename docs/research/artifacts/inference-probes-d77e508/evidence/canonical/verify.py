import copy
import hashlib
import json
from pathlib import Path


HERE = Path(__file__).resolve().parent
EVIDENCE = HERE.parent


def read(path):
    return json.loads(path.read_bytes())


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def is_filename_diagnostic(diagnostic):
    return diagnostic.get("code") == "noncanonical-name" and diagnostic.get(
        "message", ""
    ).endswith("is not a canonical module filename (snake_case)")


def expanded(payload, remove_filename_diagnostics):
    cases = []
    removed = 0
    for case in payload["cases"]:
        row = copy.deepcopy(case)
        row["tables"] = [copy.deepcopy(payload["tables"][i]) for i in case["tables"]]
        for table in row["tables"]:
            if remove_filename_diagnostics:
                diagnostics = table["diagnostics"]
                removed += sum(is_filename_diagnostic(d) for d in diagnostics)
                table["diagnostics"] = [
                    d for d in diagnostics if not is_filename_diagnostic(d)
                ]
        cases.append(row)
    return cases, removed


original_manifest = read(EVIDENCE / "artifact-hashes.json")
for name, expected in original_manifest.items():
    path = EVIDENCE / name
    assert digest(path) == expected["sha256"], name
    assert path.stat().st_size == expected["bytes"], name

legacy_inputs = read(EVIDENCE / "parity/inputs.json")
canonical_inputs = read(HERE / "inputs.json")
assert len(legacy_inputs) == len(canonical_inputs) == 956
source_modules = 0
for legacy, canonical in zip(legacy_inputs, canonical_inputs):
    assert legacy["id"] == canonical["id"]
    assert legacy["entry"] == canonical["entry"]
    assert len(legacy["modules"]) == len(canonical["modules"])
    for old_module, new_module in zip(legacy["modules"], canonical["modules"]):
        for key in ["name", "source", "sha256"]:
            assert old_module[key] == new_module[key], (legacy["id"], key)
        assert old_module["path"] == new_module["sourcePath"]
        assert new_module["logical_path"] == new_module["name"] + ".wzi"
        assert hashlib.sha256(new_module["source"].encode("utf-8")).hexdigest() == new_module["sha256"]
        source_modules += 1

population = read(HERE / "population.json")
assert population["standalonePrograms"] == 951
assert len(population["graphs"]) == 5
assert population["totalCases"] == 956
assert (HERE / "before.json").read_bytes() == (HERE / "after.json").read_bytes()

comparisons = {}
captures = {}
for label in ["before", "after"]:
    capture = read(HERE / (label + "-capture.json"))
    original_capture = read(EVIDENCE / "parity" / (label + "-capture.json"))
    assert capture["exitCode"] == 0 and capture["sourceStable"]
    assert capture["head"] == population["baseCommit"]
    assert capture["sourceHashes"] == original_capture["sourceHashes"]
    assert capture["inputsSha256"] == digest(HERE / "inputs.json")
    assert capture["harnessSha256"] == digest(HERE / "harness.rs")
    assert capture["payloadSha256"] == digest(HERE / (label + ".json"))
    assert capture["logSha256"] == digest(HERE / (label + ".log"))
    legacy_payload = read(EVIDENCE / "parity" / (label + ".json"))
    canonical_payload = read(HERE / (label + ".json"))
    left, removed = expanded(legacy_payload, True)
    right, _ = expanded(canonical_payload, False)
    assert left == right
    assert removed == 962
    assert not any(
        is_filename_diagnostic(d)
        for table in canonical_payload["tables"]
        for d in table["diagnostics"]
    )
    comparisons[label] = {
        "expandedCaseCount": len(left),
        "removedFilenameDiagnosticOccurrences": removed,
        "allOtherExpandedTableFieldsAndSyntaxDiagnosticsEqual": True,
    }
    captures[label] = {
        key: value for key, value in capture.items() if key != "sourceHashes"
    }

result = {
    "schemaVersion": 1,
    "baseCommit": population["baseCommit"],
    "scope": "Separate canonical logical-filename supplement to the preserved original probe/recovery parity evidence.",
    "population": {"standalonePrograms": 951, "originalProjectGraphs": 5, "cases": 956, "inputModuleOccurrences": source_modules},
    "baselineWorktree": "C:/Users/isaac/Documents/wizards-ink-g022-probes-baseline",
    "changedWorktree": "C:/Users/isaac/Documents/wizards-ink-g022-probes",
    "logicalFilenamePolicy": "main.wzi for standalone programs; <module name>.wzi for project modules. Original source paths, exact source bytes, source hashes, case order, module order and entry indices are unchanged.",
    "inputsSha256": digest(HERE / "inputs.json"),
    "harnessSha256": digest(HERE / "harness.rs"),
    "beforeAfterByteEqual": True,
    "payloadSha256": digest(HERE / "before.json"),
    "payloadBytes": (HERE / "before.json").stat().st_size,
    "originalEvidencePayloadsUnchanged": len(original_manifest),
    "originalArtifactManifestSha256": digest(EVIDENCE / "artifact-hashes.json"),
    "captureSourceMapsEqualOriginalBeforeAndAfter": True,
    "captures": captures,
    "legacyToCanonical": comparisons,
    "limits": [
        "This corrects the harness filename metadata; it does not change compiler production code or input source bytes.",
        "The comparison includes syntax diagnostics and every module/prelude ModuleTables, BodyInfo and ClosureInfo field; it does not assert allocation, timing or recovery-report-buffer cost parity.",
        "The original formatter/Clippy/full Rust gate applies to unchanged production sources. This supplement reruns only the explicit temporary full-table capture test.",
        "Ordinary pattern ownership and its separate or-pattern binding-name correction are outside this probe/recovery patch."
    ],
}
(EVIDENCE / "canonical-parity-summary.json").write_text(
    json.dumps(result, indent=2) + "\n", encoding="utf-8", newline="\n"
)
print(json.dumps({key: result[key] for key in ["population", "beforeAfterByteEqual", "payloadSha256", "payloadBytes", "originalEvidencePayloadsUnchanged", "legacyToCanonical"]}, indent=2))
