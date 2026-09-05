import argparse
import gzip
import hashlib
import json
from pathlib import Path, PurePosixPath
import re


def require(condition, message):
    if not condition:
        raise ValueError(message)


def object_pairs(pairs):
    result = {}
    for key, value in pairs:
        require(key not in result, f"duplicate JSON key: {key}")
        result[key] = value
    return result


def read_json(data):
    return json.loads(data, object_pairs_hook=object_pairs)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def local(root, name):
    path = PurePosixPath(name)
    require(name == path.as_posix() and path.parts and not path.is_absolute(), f"invalid path: {name}")
    require(".." not in path.parts and "\\" not in name and ":" not in name, f"nonlocal path: {name}")
    result = root / name
    require(result.resolve().is_relative_to(root.resolve()), f"escaped path: {name}")
    for item in (result, *result.parents):
        if item == root:
            break
        require(not item.is_symlink() and not getattr(item, "is_junction", lambda: False)(), f"linked path: {name}")
    return result


def check_bytes(data, size, sha, name):
    require(len(data) == size and digest(data) == sha, f"identity differs: {name}")


def accepted_entry(owner, inventory, entry):
    record = inventory["files"][entry]
    if owner == "patterns":
        return record["storage"], record["encoding"], record["sha256"], record["bytes"]
    return entry, record["encoding"], record["originalSha256"], record["originalBytes"]


def verify(root, repository=None):
    inventory_path = local(root, "archive.json")
    inventory = read_json(inventory_path.read_bytes())
    require(inventory["schemaVersion"] == 1, "unsupported schema")
    expected = inventory["files"]
    actual = set()
    for path in root.rglob("*"):
        name = path.relative_to(root).as_posix()
        local(root, name)
        if path.is_file() and path != inventory_path:
            actual.add(name)
    require(actual == set(expected), f"inventory differs: extra={sorted(actual-set(expected))}, missing={sorted(set(expected)-actual)}")
    raw = {}
    for name, record in expected.items():
        stored = local(root, name).read_bytes()
        check_bytes(stored, record["bytes"], record["sha256"], name)
        require(record["encoding"] in ("gzip", "identity"), f"unknown encoding: {name}")
        data = gzip.decompress(stored) if record["encoding"] == "gzip" else stored
        logical = record["rawPath"]
        local(root, logical)
        require(logical not in raw, f"duplicate decoded path: {logical}")
        check_bytes(data, record["rawBytes"], record["rawSha256"], logical)
        raw[logical] = data
    require(sum(record["bytes"] for record in expected.values()) == inventory["storedBytes"], "stored byte total differs")
    encoded = json.dumps(expected, sort_keys=True, separators=(",", ":")).encode()
    require(digest(encoded) == inventory["payloadInventorySha256"], "inventory aggregate differs")

    gate = read_json(raw["packet/gate.json"])
    capture = read_json(raw["packet/canonical/combined-capture.json"])
    comparison = read_json(raw["packet/canonical/comparison.json"])
    review = read_json(raw["packet/composition-review.json"])
    sources = read_json(raw["source-readback.json"])
    inputs = read_json(raw["packet/compiler-inputs-before.json"])
    require(gate["base"] == capture["head"] == review["base"] == sources["base"], "base identities differ")
    require(gate["compilerInputsStable"] and capture["sourceStable"] and comparison["sourceMapsStillMatch"], "unstable recorded sources")
    require(capture["exitCode"] == 0, "capture failed")
    for check in gate["checks"]:
        require(check["exitCode"] == 0, f"gate failed: {check['name']}")
        require(digest(raw[f"packet/{check['name']}.log"]) == check["logSha256"], "gate log differs")
    counts = re.findall(rb"test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored", raw["packet/test.log"])
    totals = dict(zip(("passed", "failed", "ignored"), (sum(int(row[i]) for row in counts) for i in range(3))))
    require(totals == gate["tests"] == {"passed": 1503, "failed": 0, "ignored": 3}, "gate totals differ")
    require(len(counts) == gate["testGroups"] == 65, "test group count differs")
    require(digest(raw["packet/canonical/combined.log"]) == capture["logSha256"], "capture log differs")
    for name, key in (("inputs.json", "inputsSha256"), ("harness.rs", "harnessSha256")):
        require(digest(raw[f"packet/canonical/{name}"]) == capture[key] == comparison[key], "capture input differs")
    compiler = {row["file"]: row["sha256"] for row in inputs["files"]}
    require(len(compiler) == len(inputs["files"]) == 1540, "compiler population differs")
    aggregate = hashlib.sha256()
    for row in inputs["files"]:
        aggregate.update(json.dumps(row, sort_keys=True).encode())
    require(aggregate.hexdigest() == inputs["sha256"] == sources["compilerInputs"]["sha256"], "compiler aggregate differs")
    require(len(capture["sourceHashes"]) == 1440, "capture source population differs")
    require(all(compiler.get(name) == sha for name, sha in capture["sourceHashes"].items()), "capture/gate source maps differ")
    patch = raw["packet/combined.patch"]
    require(digest(patch) == review["combinedPatchSha256"] == sources["combinedPatchSha256"], "reviewed patch differs")
    changed = re.findall(r"^diff --git a/(.+) b/\1$", patch.decode(), re.M)
    require(len(changed) == len(set(changed)) == 21, "patch path population differs")
    require(changed == [row["path"] for row in sources["bindings"]], "source binding population differs")
    accepted = {}
    for owner, record in sources["acceptedArchives"].items():
        data = raw[record["copy"]]
        check_bytes(data, record["bytes"], record["sha256"], record["copy"])
        accepted[owner] = read_json(data)
        if repository:
            require(local(repository, record["path"]).read_bytes() == data, "accepted inventory differs")
    require(set(gate["sourceCommits"]) == {record["sourceCommit"] for record in sources["acceptedArchives"].values()}, "accepted commits differ")
    kinds = {kind: 0 for kind in ("merged", "accepted", "deleted")}
    for row in sources["bindings"]:
        name, kind = row["path"], row["kind"]
        kinds[kind] += 1
        if kind == "deleted":
            require(name not in compiler and name not in capture["sourceHashes"], f"deleted source in map: {name}")
            continue
        require(compiler.get(name) == capture["sourceHashes"].get(name) == row["sha256"], f"source map differs: {name}")
        if kind == "merged":
            check_bytes(raw[row["storage"]], row["bytes"], row["sha256"], name)
        else:
            owner = row["acceptedOwner"]
            storage, encoding, sha, size = accepted_entry(owner, accepted[owner], row["entry"])
            require((storage, sha, size) == (row["acceptedStorage"], row["sha256"], row["bytes"]), f"accepted source identity differs: {name}")
            if repository:
                directory = local(repository, sources["acceptedArchives"][owner]["path"]).parent
                data = local(directory, storage).read_bytes()
                data = gzip.decompress(data) if encoding == "gzip" else data
                check_bytes(data, size, sha, name)
    require(kinds == {"merged": 3, "accepted": 16, "deleted": 2}, "composition counts differ")
    payload = raw["packet/canonical/combined.json"]
    check_bytes(payload, capture["payloadBytes"], capture["payloadSha256"], "combined payload")
    require(digest(payload) == comparison["payloadSha256"] == sources["canonical"]["sha256"], "comparison payload differs")
    storage, encoding, sha, size = accepted_entry("patterns", accepted["patterns"], "canonical/final.json")
    check_bytes(payload, size, sha, "accepted pattern-final payload")
    if repository:
        directory = local(repository, sources["acceptedArchives"]["patterns"]["path"]).parent
        data = local(directory, storage).read_bytes()
        data = gzip.decompress(data) if encoding == "gzip" else data
        require(data == payload, "accepted/combined payload bytes differ")
    tables = read_json(payload)
    require(len(tables["cases"]) == 956 and len(tables["tables"]) == 875, "canonical population differs")
    require(sum(len(case["tables"]) for case in tables["cases"]) == 1918, "table reference count differs")
    require(all(0 <= index < len(tables["tables"]) for case in tables["cases"] for index in case["tables"]), "invalid table reference")
    return {"storedFiles": len(expected), "rawFiles": len(raw), "sourceBindings": kinds, "canonicalCases": 956, "acceptedRepositoryBytesChecked": repository is not None}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description="Verify retained evidence bytes without running compiler sources or capture scripts.")
    parser.add_argument("--repository", type=Path, help="also read the two accepted archives' inventories, source copies and final canonical payload")
    args = parser.parse_args()
    print(json.dumps(verify(Path(__file__).resolve().parent, args.repository.resolve() if args.repository else None)))
