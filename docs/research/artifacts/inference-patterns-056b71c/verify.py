import argparse
import gzip
import hashlib
import json
import re
from pathlib import Path, PurePosixPath

ROOT = Path(__file__).resolve().parent

def sha256(raw):
    return hashlib.sha256(raw).hexdigest()

def relative_path(value):
    path = PurePosixPath(value)
    assert not path.is_absolute() and value and all(part not in {"", ".", ".."} for part in path.parts), value
    assert "\\" not in value and ":" not in value, value
    return path

def read_entry(entry):
    path = ROOT / relative_path(entry["storage"])
    assert path.resolve().is_relative_to(ROOT), path
    raw = path.read_bytes()
    assert len(raw) == entry["storedBytes"] and sha256(raw) == entry["storedSha256"], path
    if entry["encoding"] == "gzip":
        assert raw[4:8] == b"\0\0\0\0", path
        raw = gzip.decompress(raw)
    else:
        assert entry["encoding"] == "identity", path
    assert len(raw) == entry["bytes"] and sha256(raw) == entry["sha256"], path
    return raw

parser = argparse.ArgumentParser()
parser.add_argument("--extract", type=Path)
args = parser.parse_args()
manifest = json.loads((ROOT / "archive.json").read_bytes())
expected_inventory = set(manifest["supportFiles"]) | {entry["storage"] for entry in manifest["files"].values()}
actual_inventory = {
    path.relative_to(ROOT).as_posix()
    for path in ROOT.rglob("*")
    if path.is_file() and path != ROOT / "archive.json"
}
assert actual_inventory == expected_inventory, {
    "unexpected": sorted(actual_inventory - expected_inventory),
    "missing": sorted(expected_inventory - actual_inventory),
}
for name, entry in manifest["supportFiles"].items():
    raw = (ROOT / relative_path(name)).read_bytes()
    assert len(raw) == entry["bytes"] and sha256(raw) == entry["sha256"], name
files = {name: read_entry(entry) for name, entry in manifest["files"].items()}
for name in files:
    relative_path(name)

def record(name):
    return json.loads(files[name])

for label in ("phase1-gate-final", "final-gate"):
    gate = record(label + "/validation.json")
    assert gate["sourceStable"]
    for source, digest in gate["sourceHashes"].items():
        assert sha256(files[label + "/source/" + source]) == digest, source
    for command in gate["commands"]:
        raw = files[label + "/" + command["log"]]
        assert command["exitCode"] == 0 and sha256(raw) == command["logSha256"]
        assert len(raw) == command["logBytes"]
        if "totals" in command:
            rows = re.findall(r"test result: \w+\. (\d+) passed; (\d+) failed; (\d+) ignored", raw.decode("utf-8"))
            totals = dict(zip(("passed", "failed", "ignored"), (sum(int(row[index]) for row in rows) for index in range(3))))
            assert totals == command["totals"]
            assert totals == {"passed": 1489 if label == "phase1-gate-final" else 1496, "failed": 0, "ignored": 3}

for name in files:
    if not name.endswith("-capture.json"):
        continue
    capture = record(name)
    stem = name.removesuffix("-capture.json")
    folder = str(PurePosixPath(name).parent)
    prefix = "" if folder == "." else folder + "/"
    assert capture["sourceStable"]
    assert sha256(files[stem + ".log"]) == capture["logSha256"]
    assert sha256(files[prefix + "inputs.json"]) == capture["inputsSha256"]
    assert sha256(files[prefix + "harness.rs"]) == capture["harnessSha256"]
    if capture["exitCode"] == 0:
        assert sha256(files[stem + ".json"]) == capture["payloadSha256"]
        assert len(files[stem + ".json"]) == capture["payloadBytes"]
    else:
        assert name == "extracted-capture.json" and capture["exitCode"] == 101

base = record("canonical/before-capture.json")["sourceHashes"]
for label, gate_label in (("phase1", "phase1-gate-final"), ("final", "final-gate")):
    capture = record("canonical/" + label + "-capture.json")["sourceHashes"]
    gate = record(gate_label + "/validation.json")
    changes = {name for name in base.keys() | capture.keys() if base.get(name) != capture.get(name)}
    assert changes == set(gate["sourceHashes"]) | set(gate["deletedSources"])
    for name, digest in gate["sourceHashes"].items():
        assert capture[name] == digest
    for name in gate["deletedSources"]:
        assert name not in capture

inputs = record("canonical/inputs.json")
legacy = record("inputs.json")
population = record("canonical/population.json")
assert len(inputs) == 956 and len(population["committedSources"]) == 951
for case, old_case in zip(inputs, legacy, strict=True):
    assert case["id"] == old_case["id"] and case["entry"] == old_case["entry"]
    for module, old_module in zip(case["modules"], old_case["modules"], strict=True):
        assert module["name"] == old_module["name"]
        assert module["logical_path"] == module["name"] + ".wzi"
        assert module["sourcePath"] == old_module["path"]
        assert module["source"] == old_module["source"]
        assert sha256(module["source"].encode("utf-8")) == module["sha256"] == population["committedSources"][module["sourcePath"]]
assert files["canonical/before.json"] == files["canonical/phase1.json"]
assert files["before.json"] == files["phase1.json"] == files["extracted-v2.json"]
comparison = record("canonical/comparison.json")
assert comparison["cases"] == comparison["extractionIdenticalCases"] == 956
assert comparison["repairIdenticalCases"] == 955 and len(comparison["changedCases"]) == 1
for name, details in comparison["payloads"].items():
    assert sha256(files["canonical/" + name]) == details["sha256"]
    assert len(files["canonical/" + name]) == details["bytes"]

if args.extract is not None:
    destination = args.extract.resolve()
    assert not destination.exists(), "Extraction destination must not already exist"
    destination.mkdir(parents=True)
    for name, raw in files.items():
        path = destination / relative_path(name)
        assert path.resolve().is_relative_to(destination)
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(raw)
print(f"Verified {len(files)} retained evidence files; 956 extraction cases, 955 unchanged repair cases; both complete gates passed.")
