import argparse
import gzip
import hashlib
import itertools
import json
import re
import subprocess
from pathlib import Path, PurePosixPath

ROOT = Path(__file__).resolve().parent


def sha256(raw):
    return hashlib.sha256(raw).hexdigest()


def relative_path(name):
    path = PurePosixPath(name)
    assert name and path.as_posix() == name and not path.is_absolute(), name
    assert all(part not in {".", ".."} for part in path.parts), name
    assert "\\" not in name and ":" not in name, name
    return path


def decode(entry):
    path = ROOT / relative_path(entry["storage"])
    assert path.resolve().is_relative_to(ROOT), path
    raw = path.read_bytes()
    assert len(raw) == entry["storedBytes"] and sha256(raw) == entry["storedSha256"], path
    if entry["encoding"] == "gzip":
        assert raw[4:8] == bytes(4), path
        raw = gzip.decompress(raw)
    else:
        assert entry["encoding"] == "identity", path
    assert len(raw) == entry["bytes"] and sha256(raw) == entry["sha256"], path
    return raw


parser = argparse.ArgumentParser()
parser.add_argument("--extract", type=Path)
parser.add_argument("--repository", type=Path)
args = parser.parse_args()
manifest = json.loads((ROOT / "archive.json").read_bytes())
assert manifest["baseCommit"] == "493b1996913a2d3c964a425b8e915bf53c929bb1"
expected_inventory = set(manifest["supportFiles"]) | {entry["storage"] for entry in manifest["files"].values()}
actual_inventory = set()
for path in ROOT.rglob("*"):
    assert not path.is_symlink(), path
    if path.is_file() and path != ROOT / "archive.json":
        actual_inventory.add(path.relative_to(ROOT).as_posix())
assert actual_inventory == expected_inventory, {"unexpected": sorted(actual_inventory - expected_inventory), "missing": sorted(expected_inventory - actual_inventory)}
for name, entry in manifest["supportFiles"].items():
    raw = (ROOT / relative_path(name)).read_bytes()
    assert len(raw) == entry["bytes"] and sha256(raw) == entry["sha256"], name
files = {name: decode(entry) for name, entry in manifest["files"].items()}
for name in files:
    relative_path(name)


def record(name):
    return json.loads(files[name])


def totals(raw):
    rows = re.findall(r"test result: \w+\. (\d+) passed; (\d+) failed; (\d+) ignored", raw.decode("utf-8"))
    return dict(zip(("passed", "failed", "ignored"), (sum(int(row[index]) for row in rows) for index in range(3))))


coverage = record("coverage.json")
assert sha256(files["accepted.patch"]) == coverage["patchSha256"] == "f06149e8d742791bdc87c79101f0521daf07f8a9397a45b95121b0c0730017ec"
assert len(files["accepted.patch"]) == coverage["patchBytes"]
source_paths = set(coverage["sources"])
assert len(source_paths) == 4
patch_paths = set(re.findall(r"^diff --git a/(.+) b/.*$", files["accepted.patch"].decode("utf-8"), re.MULTILINE))
assert patch_paths == source_paths
failed = record("focused-01/validation.json")
focused = record("focused-02/validation.json")
gate = record("final-gate/validation.json")
for label, validation in (("focused-01", failed), ("focused-02", focused), ("final-gate", gate)):
    assert validation["baseCommit"] == manifest["baseCommit"] and validation["sourceStable"]
    assert set(validation["sourceHashes"]) == source_paths
    for source, digest in validation["sourceHashes"].items():
        assert sha256(files[label + "/source/" + source]) == digest, (label, source)
assert focused["sourceHashes"] == gate["sourceHashes"] == {name: entry["sha256"] for name, entry in coverage["sources"].items()}
assert {name for name in source_paths if failed["sourceHashes"][name] != focused["sourceHashes"][name]} == {"crates/wizc/tests/fixtures/embedded/templates/core_oracle/program-01.wzi"}
for label, validation, code, expected in (("focused-01", failed, 101, {"passed": 2, "failed": 1, "ignored": 0}), ("focused-02", focused, 0, {"passed": 3, "failed": 0, "ignored": 0})):
    raw = files[label + "/test.log"]
    assert validation["argv"] == ["cargo", "test", "-p", "wizc", "--test", "core_oracle", "--locked"]
    assert validation["exitCode"] == code and sha256(raw) == validation["logSha256"]
    assert totals(raw) == expected
assert b"effect-in-type" in files["focused-01/test.log"]
commands = [
    ("fmt", ["cargo", "fmt", "--all"]),
    ("clippy", ["cargo", "clippy", "--all-targets", "--locked", "--", "-D", "warnings"]),
    ("tests", ["cargo", "test", "--locked"]),
]
for (name, argv), command in zip(commands, gate["commands"], strict=True):
    raw = files["final-gate/" + name + ".log"]
    assert command["argv"] == argv and command["exitCode"] == 0
    assert len(raw) == command["logBytes"] and sha256(raw) == command["logSha256"]
assert totals(files["final-gate/tests.log"]) == gate["commands"][-1]["totals"] == {"passed": 1506, "failed": 0, "ignored": 3}
assert files["focused-02/observations.json"] == files["final-gate/observations.json"]
assert sha256(files["focused-02/observations.json"]) == focused["observationsSha256"] == gate["observationsSha256"]


def output_from_observation(expected):
    output = "".join(f"e:{event}\n" for event in expected["events"])
    output += f"packed:{expected['packed']}\nguard:{str(expected['guard']).lower()}\n"
    assert len(expected["returned"]) == 1
    kind, value = next(iter(expected["returned"].items()))
    assert kind in {"Ok", "Err"}
    output += f"{kind.lower()}:{value}\n"
    for name in ("store", "copy"):
        fields = expected[name]
        output += f"{name}:{fields[0][0]}:{fields[0][1]}:{fields[1][0]}:{fields[1][1]}\n"
    return output


rows = record("focused-02/observations.json")
assert len(rows) == coverage["observationRows"] == 96
by_seed = {}
for row in rows:
    assert row["tree"] == row["vm"] == row["expected"]["output"] == output_from_observation(row["expected"])
    assert row["expected"]["copy"] == row["initial"]
    assert "@" not in row["source"]
    by_seed.setdefault(row["seed"], []).append(row)
assert len(by_seed) == coverage["cases"] == 48
configurations = set()
for pair in by_seed.values():
    assert len(pair) == 2 and {row["spelling"] for row in pair} == {"Operators", "Conditional"}
    for name in ("booleans", "returnKind", "indices", "arguments", "initial", "expected"):
        assert pair[0][name] == pair[1][name]
    configurations.add((tuple(pair[0]["booleans"]), pair[0]["returnKind"], tuple(pair[0]["indices"])))
assert configurations == set(itertools.product(itertools.product((False, True), repeat=3), ("Tail", "EarlyOk", "EarlyErr"), ((0, 1), (1, 0))))
assert sum(5 in row["expected"]["events"] for row in rows) == 48
assert sum(6 in row["expected"]["events"] for row in rows) == 72
assert coverage["spellings"] == 2 and coverage["backendExecutions"] == 192 and coverage["booleanCombinations"] == 8
mutation = record("sensitivity/mutation.json")
sensitivity = record("sensitivity/validation.json")
expected_before = record("sensitivity/expected-before-run.json")
actual = record("sensitivity/observations.json")
assert mutation["baseCommit"] == manifest["baseCommit"] and mutation["sourceHashes"] == focused["sourceHashes"]
assert sha256(files["sensitivity/expected-before-run.json"]) == mutation["expectedBeforeRunSha256"]
assert len(actual) == 1 and sensitivity["seed"] == expected_before["seed"] == actual[0]["seed"] == 3223543533
for name, value in expected_before.items():
    assert actual[0][name] == value and rows[0][name] == value
expected_output = expected_before["expected"]["output"]
assert actual[0]["tree"] == actual[0]["vm"] != expected_output
assert expected_output.count("e:4\ne:6\n") == 1
assert actual[0]["tree"] == expected_output.replace("e:4\ne:6\n", "e:4\ne:5\ne:6\n", 1)
assert sensitivity["backendsAgree"] and sensitivity["oracleRejects"] and sensitivity["exitCode"] == 101
assert sensitivity["argv"] == ["cargo", "test", "-p", "wizc", "--test", "core_oracle", "--locked", "ordinary_calls_match_an_independent_core_reference", "--", "--exact"]
assert sha256(files["sensitivity/test.log"]) == sensitivity["logSha256"]
assert sha256(files["sensitivity/observations.json"]) == sensitivity["observationsSha256"]
assert totals(files["sensitivity/test.log"]) == {"passed": 0, "failed": 1, "ignored": 0}
assert b"Core oracle mismatch" in files["sensitivity/test.log"]
assert mutation["path"] == "crates/wizc/src/lower.rs"
assert mutation["replacement"] == {"before": "T::AmpAmp => BinOp::And,", "after": "T::AmpAmp => BinOp::Or,"}
patch = files["sensitivity/mutation.patch"].decode("utf-8")
changes = [line for line in patch.splitlines() if line.startswith(("+", "-")) and not line.startswith(("+++", "---"))]
assert changes == ["-        " + mutation["replacement"]["before"], "+        " + mutation["replacement"]["after"]]
if args.repository is not None:
    before = subprocess.check_output(["git", "show", manifest["baseCommit"] + ":" + mutation["path"]], cwd=args.repository)
    old = mutation["replacement"]["before"].encode()
    new = mutation["replacement"]["after"].encode()
    assert sha256(before) == mutation["beforeSha256"] and before.count(old) == 1
    assert sha256(before.replace(old, new)) == mutation["afterSha256"]
if args.extract is not None:
    destination = args.extract.resolve()
    assert not destination.exists(), "Extraction destination must not already exist"
    destination.mkdir(parents=True)
    for name, raw in files.items():
        path = destination / relative_path(name)
        assert path.resolve().is_relative_to(destination)
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(raw)
print(f"Verified {len(files)} retained files: 48 cases, 96 observations, 192 executions; full gate 1506/0/3; shared mutation rejected independently.")
