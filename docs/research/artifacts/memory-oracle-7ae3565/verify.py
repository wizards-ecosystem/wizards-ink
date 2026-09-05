import argparse
import collections
import gzip
import hashlib
import itertools
import json
import re
from pathlib import Path, PurePosixPath

ROOT = Path(__file__).resolve().parent
BASE = "493b1996913a2d3c964a425b8e915bf53c929bb1"
CHECKPOINT = "7ae3565d3df32b781980f3793d98694a20127b96"


def sha(raw):
    return hashlib.sha256(raw).hexdigest()


def relative(name):
    path = PurePosixPath(name)
    assert name and path.as_posix() == name and not path.is_absolute(), name
    assert all(part not in {".", ".."} for part in path.parts), name
    assert "\\" not in name and ":" not in name, name
    return path


def identity(raw, entry, prefix=""):
    assert len(raw) == entry[prefix + "Bytes" if prefix else "bytes"]
    assert sha(raw) == entry[prefix + "Sha256" if prefix else "sha256"]


parser = argparse.ArgumentParser()
parser.add_argument("--extract", type=Path)
args = parser.parse_args()
manifest = json.loads((ROOT / "archive.json").read_bytes())
assert manifest["baseCommit"] == BASE and manifest["rootCheckpoint"] == CHECKPOINT
expected_inventory = set(manifest["supportFiles"]) | {
    entry["storage"] for entry in manifest["files"].values()
}
actual_inventory = set()
for path in ROOT.rglob("*"):
    assert not path.is_symlink(), path
    if path.is_file() and path != ROOT / "archive.json":
        actual_inventory.add(path.relative_to(ROOT).as_posix())
assert actual_inventory == expected_inventory, {
    "unexpected": sorted(actual_inventory - expected_inventory),
    "missing": sorted(expected_inventory - actual_inventory),
}
for name, entry in manifest["supportFiles"].items():
    identity((ROOT / relative(name)).read_bytes(), entry)
files = {}
for name, entry in manifest["files"].items():
    relative(name)
    path = ROOT / relative(entry["storage"])
    assert path.resolve().is_relative_to(ROOT)
    raw = path.read_bytes()
    identity(raw, entry, "stored")
    if entry["encoding"] == "gzip":
        assert raw[4:8] == bytes(4)
        raw = gzip.decompress(raw)
    else:
        assert entry["encoding"] == "identity"
    identity(raw, entry)
    files[name] = raw


def record(name):
    return json.loads(files[name])


def map_rows(rows):
    result = {}
    for row in rows:
        relative(row["path"])
        assert row["path"] not in result
        assert re.fullmatch("[0-9a-f]{64}", row["sha256"])
        assert isinstance(row["bytes"], int) and row["bytes"] >= 0
        result[row["path"]] = row
    return result


def totals(raw):
    rows = re.findall(rb"test result: \w+\. (\d+) passed; (\d+) failed; (\d+) ignored", raw)
    return dict(zip(("passed", "failed", "ignored"),
                    (sum(int(row[index]) for row in rows) for index in range(3))))


summary = record("summary.json")
gate = record("full-01/validation.json")
focused = record("focused-01/validation.json")
formatted = record("format-01/validation.json")
owned = set(gate["ownedPaths"])
assert len(owned) == 5
assert sha(files["accepted.patch"]) == summary["patch"]["sha256"] == "ab2b96ee2183116872016c714cd91c32d5b65e97b6c3f59b002576590efb72d7"
assert len(files["accepted.patch"]) == summary["patch"]["bytes"] == 37477
patch_paths = set(re.findall(r"^diff --git a/(.+) b/.*$", files["accepted.patch"].decode(), re.MULTILINE))
assert patch_paths == owned == set(summary["patch"]["paths"])
assert summary["patch"]["reverseApplyCheckExit"] == 0
overlay = record("validator-overlay.json")
assert overlay["base"] == BASE
overlay_sources = map_rows(overlay["files"])
assert len(overlay_sources) == 5 and not (set(overlay_sources) & owned)

expected_commands = {
    "format-01": [["cargo", "fmt", "--all"]],
    "focused-01": [
        ["cargo", "test", "-p", "wizc", "--lib", "--locked", "vm::memory::oracle::"],
        ["cargo", "test", "-p", "wizc", "--test", "memory", "--locked",
         "ownership::ordinary_snapshots_and_normal_cleanup_match_independent_values", "--", "--exact"],
    ],
    "full-01": [["cargo", "fmt", "--all"],
                ["cargo", "clippy", "--all-targets", "--locked", "--", "-D", "warnings"],
                ["cargo", "test", "--locked"]],
}
maps = {}
for label, validation in (("format-01", formatted), ("focused-01", focused), ("full-01", gate)):
    assert validation["base"] == BASE and set(validation["ownedPaths"]) == owned
    before = map_rows(record(label + "/compiler-inputs-before.json"))
    after = map_rows(record(label + "/compiler-inputs-after.json"))
    assert len(before) == len(after) == 1545
    assert set(before) == set(after)
    assert validation["compilerInputsStable"] == (before == after)
    sources = map_rows(validation["sourceHashes"])
    assert set(sources) == owned
    for path in owned:
        identity(files[label + "/source/" + path], before[path])
        assert sources[path] == after[path]
    assert validation["sourceStable"] == all(before[path] == after[path] for path in owned)
    for path, row in overlay_sources.items():
        assert before[path] == after[path] == row
    for command, expected in zip(validation["commands"], expected_commands[label], strict=True):
        assert command["command"] == expected and command["exitCode"] == 0
        identity(files[label + "/" + command["log"]], command)
    maps[label] = (before, after)
assert not formatted["sourceStable"] and not formatted["compilerInputsStable"]
assert focused["sourceStable"] and focused["compilerInputsStable"]
assert gate["sourceStable"] and gate["compilerInputsStable"]
assert maps["format-01"][1] == maps["focused-01"][0] == maps["full-01"][0]
assert {p for p in owned if maps["format-01"][0][p] != maps["format-01"][1][p]} == {
    "crates/wizc/src/vm/memory/oracle.rs", "crates/wizc/src/vm/memory/reference.rs",
    "crates/wizc/tests/memory/ownership.rs",
}
assert totals(files["focused-01/symbolic.log"]) == {"passed": 2, "failed": 0, "ignored": 0}
assert totals(files["focused-01/ordinary.log"]) == {"passed": 1, "failed": 0, "ignored": 0}
assert totals(files["full-01/tests.log"]) == summary["testTotals"] == {"passed": 1513, "failed": 0, "ignored": 3}
assert sha(files["full-01/validation.json"]) == summary["validationSha256"]
for name in ("expected-before.json", "observations.json", "coverage.json"):
    assert files["focused-01/observations/" + name] == files["full-01/observations/" + name]
assert sha(files["full-01/observations/observations.json"]) == summary["observationsSha256"]


def integer(value):
    return {"int": value}


def sequence(items):
    return {"list": items}


def row(items):
    return sequence([integer(value) for value in items])


def matrix(items):
    return sequence([row(values) for values in items])


def original(data):
    return [[10, 20], [30, 40]] if data == 0 else [[-4, 7], [9, -2]]


expected_cases = set()
for flag, index, data in itertools.product(("false", "true"), range(2), range(2)):
    expected_cases.add(f"snapshot-{flag}-{index}-{data}")
for index, data in itertools.product(range(2), range(2)):
    expected_cases.add(f"transfers-{index}-{data}")
for flag, index in itertools.product(("false", "true"), range(2)):
    expected_cases.add(f"projection-{flag}-{index}")
for family, flag, alternate in itertools.product(("diamond", "cleanup"), ("false", "true"), ("false", "true")):
    expected_cases.add(f"{family}-{flag}-{alternate}")
expected = record("full-01/observations/expected-before.json")
observed = record("full-01/observations/observations.json")
assert len(expected) == len(observed) == len(expected_cases) == 24
assert {entry["case"] for entry in expected} == {entry["case"] for entry in observed} == expected_cases
by_case = {entry["case"]: entry for entry in observed}
families = collections.Counter()
for entry in expected:
    parts = entry["case"].split("-")
    family = parts[0]
    closed = []
    if family == "snapshot":
        flag, index, data = parts[1] == "true", int(parts[2]), int(parts[3])
        old = original(data)
        updated = [values[:] for values in old]
        replacement = (101 if flag else 201) + data * 5
        updated[index] = [replacement, replacement + 1]
        value = {"tuple": [matrix(old), matrix(updated)]}
        inputs = [matrix(old), {"bool": flag}]
    elif family == "transfers":
        index, data = map(int, parts[1:])
        selected = original(data)[index][:]
        selected[0] = 50 + data
        value = {"some": row(selected)}
        inputs = [matrix(original(data))]
    elif family == "projection":
        replaced, index = parts[1] == "true", int(parts[2])
        family = "replaced" if replaced else "stable"
        value = row(original(0)[index])
        inputs = [matrix(original(0)), matrix(original(1))]
    elif family == "diamond":
        flag = parts[1] == "true"
        value = row([101, 102] if flag else [201, 202])
        inputs = [row([101, 102]), row([201, 202]), {"bool": flag}]
    else:
        assert family == "cleanup"
        flag, reverse = parts[1] == "true", parts[2] == "true"
        value = {"tuple": [row([7, 8]), integer(11 if flag else 22)]}
        inputs = [{"resource": 101}, {"resource": 202}, {"bool": flag}, row([7, 8])]
        closed = [101, 202] if reverse else [202, 101]
    independently_expected = {"value": value, "closed": closed}
    assert entry["inputs"] == inputs and entry["expected"] == independently_expected
    assert entry["family"] == family
    families[family] += 1
    for stage in ("before", "after"):
        actual = by_case[entry["case"]][stage]
        assert actual["observation"] == independently_expected
        assert actual["claimsCreated"] == actual["claimsRetired"] > 0
        assert len(actual["visited"]) == len(set(actual["visited"])) > 0
        assert all(release[0] in actual["visited"] for release in actual["releases"])
        assert all(borrow[0] in actual["visited"] for borrow in actual["borrowed"])
    assert len(by_case[entry["case"]]["after"]["borrowed"]) == (1 if family == "stable" else 0)
coverage = record("full-01/observations/coverage.json")
assert coverage["pairs"] == 24
assert coverage["families"] == families == {"snapshot": 8, "transfers": 4, "stable": 2, "replaced": 2, "diamond": 4, "cleanup": 4}
assert set(coverage["executedTransferFamilies"]) == {"Move", "TakeLoad", "TakeStore", "TakeReadPath", "TakeWritePath", "TakeProject", "TakeSome"}
assert coverage["executedReleaseEdges"] == ["fallthrough", "target"]
assert coverage["constructorWindows"] == "disjoint" and not coverage["runtimeExecutionOfConstructedBytecode"]

sensitivity = record("sensitivity/validation.json")
prepared = record("sensitivity/prepared.json")
expected_before = record("sensitivity/expected-before.json")
actual = record("sensitivity/actual.json")
source_hashes = map_rows(gate["sourceHashes"])
assert sensitivity["inputsStable"] and sensitivity["acceptedSourcesUnchanged"] and sensitivity["expectedMatched"]
assert sensitivity["before"] == sensitivity["after"] == prepared["inputs"]
assert map_rows(prepared["acceptedSourceHashes"]) == source_hashes
for row in sensitivity["before"]:
    identity(files["sensitivity/" + row["path"]], row)
assert sensitivity["preparedSha256"] == sha(files["sensitivity/prepared.json"])
assert sensitivity["actualSha256"] == sha(files["sensitivity/actual.json"])
assert files["sensitivity/reference.rs"] == files["full-01/source/crates/wizc/src/vm/memory/reference.rs"]
assert expected_before["modelSha256"] == sha(files["sensitivity/reference.rs"])
assert actual == expected_before["expected"] == json.loads(files["sensitivity/execute.log"])
assert actual == {
    "baseline": "Observation { value: Tuple([List([Int(1), Int(2)]), List([Int(9), Int(2)])]), closed: [] }",
    "alteredError": "pc 3 Write(0, Index(2), 3, false): read of empty register 0",
}
assert expected_before["baselineFirstInstruction"] == "Copy(1, 0)"
assert expected_before["alteredFirstInstruction"] == "Move(1, 0)"
assert expected_before["createdUtc"] <= prepared["recordedBeforeCommandsUtc"] <= sensitivity["finishedUtc"]
assert len(sensitivity["commands"]) == 2
assert sensitivity["commands"][0]["command"] == ["rustc", "--edition=2024", "main.rs", "-o", "model-sensitivity.exe"]
assert len(sensitivity["commands"][1]["command"]) == 1
assert sensitivity["commands"][1]["command"][0].endswith("model-sensitivity.exe")
for command in sensitivity["commands"]:
    assert command["exitCode"] == 0
    identity(files["sensitivity/" + command["log"]], command)
review = record("root-positive-review.json")
assert review["rootBase"] == CHECKPOINT and review["isolatedBase"] == BASE
assert review["sourceHashes"] == {path: row["sha256"] for path, row in source_hashes.items()}
assert review["patchSha256"] == sha(files["accepted.patch"])
assert review["fullValidationSha256"] == sha(files["full-01/validation.json"])
assert review["observationsSha256"] == sha(files["full-01/observations/observations.json"])
assert review["pairs"] == 24 and review["families"] == families
assert review["isolatedFullTests"] == summary["testTotals"]
assert review["positiveModelReviewedBeforeSensitivity"]
assert review["sensitivity"]["expectedBeforeSha256"] == sha(files["sensitivity/expected-before.json"])
assert review["sensitivity"]["actualSha256"] == sha(files["sensitivity/actual.json"])

if args.extract is not None:
    destination = args.extract.resolve()
    assert not destination.exists(), "Extraction destination must not already exist"
    destination.mkdir(parents=True)
    for name, raw in files.items():
        path = destination / relative(name)
        assert path.resolve().is_relative_to(destination)
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(raw)
print(f"Verified {len(files)} retained files: 24 symbolic pairs, isolated full gate 1513/0/3, expected standalone symbolic rejection; no constructed-bytecode runtime execution.")
