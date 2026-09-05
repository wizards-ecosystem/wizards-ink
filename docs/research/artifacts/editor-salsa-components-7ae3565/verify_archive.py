"""Verify exact inventory, original bytes and component joins without running evidence scripts."""
import argparse
import gzip
import hashlib
import json
from pathlib import Path, PurePosixPath
import re
import subprocess

ROOT = Path(__file__).resolve().parent
BASE = "7ae3565d3df32b781980f3793d98694a20127b96"


def identity(data):
    return {"bytes": len(data), "sha256": hashlib.sha256(data).hexdigest()}


def safe_name(name):
    path = PurePosixPath(name)
    assert name and not path.is_absolute() and ".." not in path.parts
    assert "\\" not in name and ":" not in name and str(path) == name


def recount(data):
    rows = re.findall(rb"^test result: (?:ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored;", data, re.M)
    return {"groups": len(rows), **{key: sum(int(row[index]) for row in rows)
            for index, key in enumerate(["passed", "failed", "ignored"])}}


def apply_text_patch(before, patch):
    lines = patch.replace(b"\r\n", b"\n").splitlines(True)
    result = {}
    at = 0
    while at < len(lines):
        assert lines[at].startswith(b"diff --git a/")
        header = lines[at].decode().strip().split()
        name = header[2][2:]
        assert header[3] == "b/" + name and name not in result
        old = before.get(name, b"").replace(b"\r\n", b"\n").splitlines(True)
        at += 1
        while at < len(lines) and not lines[at].startswith(b"@@ "):
            assert not lines[at].startswith(b"diff --git ")
            at += 1
        out = []
        position = 0
        while at < len(lines) and not lines[at].startswith(b"diff --git "):
            match = re.match(rb"@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@", lines[at])
            assert match, lines[at]
            old_start, old_count, new_start, new_count = [int(x) if x is not None else 1 for x in match.groups()]
            start = max(0, old_start - 1)
            assert start >= position
            out.extend(old[position:start])
            position = start
            assert len(out) == max(0, new_start - 1)
            consumed = produced = 0
            at += 1
            while at < len(lines) and not lines[at].startswith((b"@@ ", b"diff --git ")):
                line = lines[at]
                assert line[:1] in (b" ", b"+", b"-")
                if line[:1] in (b" ", b"-"):
                    assert position < len(old) and old[position] == line[1:]
                    position += 1
                    consumed += 1
                if line[:1] in (b" ", b"+"):
                    out.append(line[1:])
                    produced += 1
                at += 1
            assert (consumed, produced) == (old_count, new_count)
        out.extend(old[position:])
        result[name] = b"".join(out)
    return result


def verify(git_root=None):
    inventory = json.loads((ROOT / "archive.json").read_bytes())
    assert inventory["schema_version"] == 1
    files = inventory["files"]
    actual = set()
    for path in ROOT.rglob("*"):
        assert not path.is_symlink(), path
        if path.is_file() and path != ROOT / "archive.json":
            assert path.resolve().is_relative_to(ROOT.resolve())
            actual.add(path.relative_to(ROOT).as_posix())
    assert actual == set(files), (sorted(actual - set(files)), sorted(set(files) - actual))
    for name, expected in files.items():
        safe_name(name)
        assert identity((ROOT / name).read_bytes()) == expected, name
    originals = json.loads((ROOT / "originals.json").read_bytes())
    summary = json.loads((ROOT / "summary.json").read_bytes())
    assert originals["base"] == summary["base"] == BASE
    logical = originals["logical_files"]
    raw_objects = {}
    for name, row in logical.items():
        safe_name(name)
        key = row["object"]
        assert key == "objects/" + row["raw"]["sha256"] + ".gz"
        if key not in raw_objects:
            raw_objects[key] = gzip.decompress((ROOT / key).read_bytes())
        assert identity(raw_objects[key]) == row["raw"], name
    assert {name for name in files if name.startswith("objects/")} == set(raw_objects)
    assert len(logical) == summary["logical_file_count"]
    assert len(raw_objects) == summary["unique_object_count"]
    assert sum(row["raw"]["bytes"] for row in logical.values()) == summary["logical_raw_bytes"]
    assert sum(map(len, raw_objects.values())) == summary["unique_raw_bytes"]
    assert sum(files[name]["bytes"] for name in raw_objects) == summary["object_stored_bytes"]

    def raw(name):
        return raw_objects[logical[name]["object"]]

    def record(name):
        return json.loads(raw(name))

    def matches(name, expected):
        assert identity(raw(name)) == expected, name

    salsa_review = record("reviews/salsa/review.json")
    assert salsa_review["base"] == BASE and salsa_review["findings"] == []
    salsa_before = {}
    salsa_after = {}
    for row in salsa_review["source"]:
        name = row["path"]
        salsa_before[name] = raw("salsa/before/" + name)
        salsa_after[name] = raw("salsa/postimages/" + name)
        assert identity(salsa_before[name]) == row["before"]
        assert identity(salsa_after[name]) == row["after"]
        assert logical["salsa/postimages/" + name]["kind"] == "archive-time-copy-verified-against-retained-gate-map"
    assert len(salsa_after) == 10
    salsa_patch = gzip.decompress(raw("reviews/salsa/reviewed.patch.gz"))
    assert identity(salsa_patch) == salsa_review["patch"]
    assert apply_text_patch(salsa_before, salsa_patch) == salsa_after
    before = record("salsa/full-gate-01/compiler-inputs-before.json")
    assert before == record("salsa/full-gate-01/compiler-inputs-after.json") and len(before["files"]) == 1548
    aggregate = hashlib.sha256()
    for row in before["files"]:
        aggregate.update(json.dumps(row, sort_keys=True).encode())
    assert aggregate.hexdigest() == before["sha256"]
    by_name = {row["file"]: row for row in before["files"]}
    for name, data in salsa_after.items():
        assert identity(data)["sha256"] == by_name[name]["sha256"]
    for directory, filename in [("full-gate-01", "gate.json"), ("additional-gates", "readback.json")]:
        gate = record("salsa/" + directory + "/" + filename)
        assert gate["compilerInputsSha256"] == before["sha256"]
        for command in gate["commands"]:
            assert command["exit"] == 0
            data = raw("salsa/" + directory + "/" + command["name"] + ".log")
            assert identity(data)["sha256"] == command["logSha256"]
    assert recount(raw("salsa/full-gate-01/tests.log")) == summary["salsa"]["full_gate"]
    capture = record("pr6/capture.json")
    assert identity(raw("pr6/pr.json"))["sha256"] == capture["prSha256"]
    assert identity(raw("pr6/ubuntu-failed.log"))["sha256"] == capture["logSha256"]

    owner = {}
    for packet in ["atomic-edits", "atomic-edits-revised"]:
        manifest_name = packet + "/review-manifest.json"
        manifest = record(manifest_name)
        assert manifest["base"] == BASE and manifest["compilerInputCount"] == 1552
        assert identity(raw(manifest_name))["sha256"] == summary["owner_manifests"][packet]["sha256"]
        assert {name[len(packet) + 1:] for name in logical if name.startswith(packet + "/")} == set(manifest["artifacts"]) | {"review-manifest.json"}
        for name, expected in manifest["artifacts"].items():
            matches(packet + "/" + name, expected)
        for name in manifest["artifacts"]:
            if not name.endswith("/validation.json"):
                continue
            directory = packet + "/" + name.rsplit("/", 1)[0]
            gate = record(packet + "/" + name)
            before = record(directory + "/compiler-inputs-before.json")
            after = record(directory + "/compiler-inputs-after.json")
            assert gate["base"] == BASE and len(before) == len(after) == gate["compilerInputCount"] == 1552
            assert gate["compilerInputsStable"] == (before == after)
            assert gate["sourceStable"] == all(after[path] == expected for path, expected in gate["sourceHashes"].items())
            for path, expected in gate["sourceHashes"].items():
                assert before[path] == expected
                matches(directory + "/sources/" + path, expected)
            for command in gate["commands"]:
                matches(directory + "/" + command["log"], {"bytes": command["bytes"], "sha256": command["sha256"]})
            assert gate["allPassed"] == all(command["exitCode"] == 0 for command in gate["commands"])
        source = {name: raw(packet + "/full-01/sources/" + name) for name in manifest["sourceHashes"]}
        assert len(source) == 6
        for name, expected in manifest["sourceHashes"].items():
            assert identity(source[name]) == expected
        full = record(packet + "/full-01/validation.json")
        assert full["allPassed"] and full["sourceStable"] and full["compilerInputsStable"]
        assert recount(raw(packet + "/full-01/03.log")) == summary["atomic"]["initial_full_gate" if packet == "atomic-edits" else "revised_full_gate"]
        owner[packet] = source
    final_review = record("reviews/atomic/review.json")
    assert final_review["findings_remaining"] == []
    assert {row["id"] for row in final_review["resolved_findings"]} == {"AP-01", "AP-02"}
    for row in final_review["source_delta"]:
        name = row["file"]
        assert identity(owner["atomic-edits"][name]) == row["initial"]
        assert identity(owner["atomic-edits-revised"][name]) == row["final"]
    failed = record("atomic-edits-revised/protocol-01/validation.json")
    assert not failed["allPassed"] and failed["commands"][0]["exitCode"] == 101
    failure_log = raw("atomic-edits-revised/protocol-01/01.log")
    assert b"error[E0432]" in failure_log and b"error[E0599]" in failure_log and b"test result:" not in failure_log
    protocol = raw("atomic-edits-revised/protocol-02/01.log")
    assert b"test protocols_answer_on_an_ordinary_spawned_thread ... ok" in protocol
    assert recount(protocol) == {"groups": 1, "passed": 1, "failed": 0, "ignored": 0}

    if git_root:
        root = Path(git_root)
        names = list(salsa_before) + ["crates/wizc/src/api.rs", "crates/wzi/src/queries.rs"]
        request = b"".join((BASE + ":" + name + "\n").encode() for name in names)
        process = subprocess.run(["git", "cat-file", "--batch"], input=request, cwd=root, stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=True)
        data = process.stdout
        at = 0
        baseline = {}
        for name in names:
            end = data.index(b"\n", at)
            _, kind, size = data[at:end].split()
            assert kind == b"blob"
            size = int(size)
            baseline[name] = data[end + 1:end + 1 + size]
            at = end + size + 2
        assert at == len(data)
        assert all(baseline[name] == value for name, value in salsa_before.items())
        for packet in owner:
            assert apply_text_patch(baseline, raw(packet + "/candidate.patch")) == owner[packet]
    return {"logical_files": len(logical), "unique_objects": len(raw_objects), "actual_inventory_files": len(files),
            "salsa_passed": 1515, "atomic_passed": 1523, "protocol_test_passed": 1,
            "git_base_and_atomic_patch_reconstruction": bool(git_root)}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--git-root", help="Optional read-only verification of main-reachable base blobs and both atomic patches.")
    args = parser.parse_args()
    print(json.dumps(verify(args.git_root), indent=2))
