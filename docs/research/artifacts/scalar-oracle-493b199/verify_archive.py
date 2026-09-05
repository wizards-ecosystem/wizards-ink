import argparse
import collections
import gzip
import hashlib
import json
from pathlib import Path, PurePosixPath
import re
import subprocess


def require(condition, message):
    if not condition:
        raise ValueError(message)


def pairs(items):
    result = {}
    for key, value in items:
        require(key not in result, f"duplicate JSON key: {key}")
        result[key] = value
    return result


def read_json(data):
    return json.loads(data, object_pairs_hook=pairs)


def sha(data):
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


def identity(data, size, digest, name):
    require(len(data) == size and sha(data) == digest, f"identity differs: {name}")


def patch_files(data):
    files = {}
    current = None
    for line in data.splitlines(keepends=True):
        match = re.fullmatch(rb"diff --git a/(.+) b/\1\n", line)
        if match:
            current = match[1].decode()
            require(current not in files, "duplicate patch path")
            files[current] = []
        else:
            require(current is not None, "patch lacks file header")
            files[current].append(line)
    return files


def apply_hunks(before, lines):
    original = before.splitlines(keepends=True)
    output = []
    position = 0
    at = 0
    while at < len(lines) and not lines[at].startswith(b"@@"):
        require(lines[at].startswith((b"new file mode ", b"--- ", b"+++ ")), "unexpected patch metadata")
        at += 1
    require(at < len(lines), "patch has no hunks")
    while at < len(lines):
        match = re.fullmatch(rb"@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@\n", lines[at])
        require(match is not None, "invalid patch hunk")
        start, count, target, added = [int(value) if value is not None else 1 for value in match.groups()]
        index = start if count == 0 else start - 1
        require(position <= index <= len(original), "patch hunk outside base")
        output.extend(original[position:index])
        position = index
        require(len(output) == (target if added == 0 else target - 1), "patch target offset differs")
        consumed = emitted = 0
        at += 1
        while at < len(lines) and not lines[at].startswith(b"@@"):
            line = lines[at]
            require(line[:1] in (b" ", b"+", b"-"), "invalid patch content")
            if line[:1] in (b" ", b"-"):
                require(position < len(original) and original[position] == line[1:], "patch base differs")
                position += 1
                consumed += 1
            if line[:1] in (b" ", b"+"):
                output.append(line[1:])
                emitted += 1
            at += 1
        require((consumed, emitted) == (count, added), "patch hunk counts differ")
    output.extend(original[position:])
    return b"".join(output)


def git_blobs(repository, commit, names):
    request = "".join(f"{commit}:{name}\n" for name in names).encode()
    raw = subprocess.run(["git", "-C", str(repository), "cat-file", "--batch"], input=request, stdout=subprocess.PIPE, check=True).stdout
    result = {}
    at = 0
    for name in names:
        end = raw.index(b"\n", at)
        header = raw[at:end].decode().split()
        at = end + 1
        if header[-1] == "missing":
            result[name] = None
            continue
        require(header[1] == "blob", "Git object is not a blob")
        size = int(header[2])
        result[name] = raw[at:at + size]
        require(len(result[name]) == size and raw[at + size:at + size + 1] == b"\n", "truncated Git blob")
        at += size + 1
    require(at == len(raw), "unexpected Git batch output")
    return result


def aggregate(rows):
    digest = hashlib.sha256()
    for row in rows:
        digest.update(json.dumps(row, sort_keys=True).encode())
    return digest.hexdigest()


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
        identity(stored, record["bytes"], record["sha256"], name)
        require(record["encoding"] in ("gzip", "identity"), "unknown encoding")
        data = gzip.decompress(stored) if record["encoding"] == "gzip" else stored
        logical = record["rawPath"]
        local(root, logical)
        require(logical not in raw, "duplicate decoded path")
        identity(data, record["rawBytes"], record["rawSha256"], logical)
        raw[logical] = data
    require(sum(record["bytes"] for record in expected.values()) == inventory["storedBytes"], "stored byte total differs")
    require(sha(json.dumps(expected, sort_keys=True, separators=(",", ":")).encode()) == inventory["payloadInventorySha256"], "inventory aggregate differs")

    source = read_json(raw["source-readback.json"])
    reconciliation = read_json(raw["reconciliation.json"])
    compiler = read_json(raw["first-gate/compiler-inputs.json"])
    base = source["base"]
    require(base == inventory["baseCommit"] == reconciliation["base"], "base identities differ")
    mapping = {row["file"]: row["sha256"] for row in compiler["files"]}
    require(len(mapping) == len(compiler["files"]) == 1543, "compiler population differs")
    require(aggregate(compiler["files"]) == compiler["sha256"] == source["compilerInputMapSha256"] == reconciliation["compilerInputs"]["aggregate"], "compiler aggregate differs")
    for attempt, totals in (("first-gate", {"passed": 803, "failed": 1, "ignored": 2}), ("successful-gate", {"passed": 1505, "failed": 0, "ignored": 3})):
        gate = read_json(raw[f"{attempt}/gate.json"])
        require(gate["base"] == base and gate["compilerInputsStable"] and gate["compilerInputsSha256"] == compiler["sha256"], "gate source identity differs")
        require([check["name"] for check in gate["checks"]] == ["fmt", "clippy", "test"], "gate order differs")
        for check in gate["checks"]:
            require(sha(raw[f"{attempt}/{check['name']}.log"]) == check["logSha256"], "gate log differs")
            code = 101 if attempt == "first-gate" and check["name"] == "test" else 0
            require(check["exit"] == code, "gate exit differs")
        rows = re.findall(rb"test result: (ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored", raw[f"{attempt}/test.log"])
        counts = {key: sum(int(row[i+1]) for row in rows) for i, key in enumerate(("passed", "failed", "ignored"))}
        derived = reconciliation["gates"][attempt]
        require(counts == totals == derived["counts"], "gate recount differs")
        require(len(rows) == derived["groups"] == (28 if attempt == "first-gate" else 66), "gate group count differs")
        require(sum(row[0] == b"FAILED" for row in rows) == derived["failedGroups"], "failed group count differs")
        require(derived["wrapperCounts"] == gate["tests"] and derived["wrapperGroups"] == gate["testGroups"], "original wrapper identity differs")
        require(derived["testLogSha256"] == sha(raw[f"{attempt}/test.log"]), "derived log identity differs")
        if attempt == "successful-gate":
            require(gate["tests"] == totals and gate["testGroups"] == len(rows), "successful wrapper recount differs")
    require(read_json(raw["first-gate/gate.json"])["tests"] == {"passed": 801, "failed": 0, "ignored": 2}, "first wrapper caveat changed")
    require(b'reports absent from the index: ["semantic-oracles-2026-09-05.md"]' in raw["first-gate/test.log"], "first failure differs")
    for record in read_json(raw["focused/focused.json"]):
        require(record["exit"] == 0 and sha(raw[f"focused/{record['log']}"]) == record["sha256"], "focused observation differs")
    for record in read_json(raw["focused/additional-checks.json"]):
        require(record["exit"] == 0 and sha(raw[f"focused/{record['name']}.log"]) == record["logSha256"], "additional observation differs")

    patch = raw["scalar.patch"]
    identity(patch, source["patchBytes"], source["patchSha256"], "scalar patch")
    files = patch_files(patch)
    names = [row["path"] for row in source["sources"]]
    require(len(names) == len(set(names)) == 5 and set(files) == set(names), "scalar patch population differs")
    originals = read_json(raw["review/readback.json"])
    followup = read_json(raw["review/followup-readback.json"])
    require(followup["original_readback_sha256"] == sha(raw["review/readback.json"]), "review ancestry differs")
    added = {}
    for row in source["sources"]:
        name = row["path"]
        local(root, name)
        reviewed = followup["sources"].get(name, originals["sources"].get(name))
        require(reviewed and reviewed["sha256"] == row["sha256"] and reviewed["bytes"] == row["bytes"], "current source review differs")
        if row["baseGitBlob"] is None:
            data = apply_hunks(b"", files[name])
            identity(data, row["bytes"], row["sha256"], name)
            added[name] = data
        else:
            require(name == ".github/workflows/ci.yml", "unexpected changed base source")
            additions = [line[1:].rstrip(b"\r\n") for line in files[name] if line.startswith(b"+") and not line.startswith(b"+++")]
            removals = [line for line in files[name] if line.startswith(b"-") and not line.startswith(b"---")]
            require(additions == [b"      - run: python scripts/scalar_oracle_vectors.py --check"] and not removals, "CI patch is not the single scalar line")
        if name.startswith("crates/"):
            require(mapping[name] == row["sha256"], "gate scalar source differs")
    require(len(added) == 4, "new scalar file count differs")
    vectors = read_json(added["crates/wizc/tests/fixtures/scalar-oracle.json"])
    counts = collections.Counter(case["operation"] for case in vectors["cases"])
    require(vectors["schema"] == 1 and len(vectors["cases"]) == 828 and len(counts) == 20 and dict(counts) == vectors["counts"], "vector population differs")
    require(len({(case["operation"], tuple(case["arguments"])) for case in vectors["cases"]}) == 828, "duplicate vector")
    for name in (b"tree_and_vm_match_independent_integer_vectors", b"complete_native_functions_match_independent_integer_vectors"):
        for log in ("focused/focused.log", "successful-gate/test.log"):
            require(b"test " + name + b" ... ok" in raw[log], "scalar execution observation missing")

    hosted = read_json(raw["hosted/readback.json"])
    require(hosted["sourceCommit"] == base, "hosted commit differs")
    for item in hosted["readbacks"]:
        require(sha(raw[f"hosted/{item['file']}"]) == item["sha256"], "hosted raw readback differs")
    for name in ("ci", "site"):
        jobs = read_json(raw[f"hosted/{name}.json"])
        require(jobs["headSha"] == base and all(not job["steps"] for job in jobs["jobs"]), "hosted step/commit claim differs")
    for name in ("windows", "site"):
        annotations = read_json(raw[f"hosted/{name}-annotations.json"])
        require(any("payments have failed or your spending limit" in row["message"] for row in annotations), "hosted annotation differs")
    tools = read_json(raw["tools/readback.json"])
    for record in tools["commands"]:
        require(record["exit"] == 0 and record["timeoutSeconds"] == 15 and sha(raw[f"tools/{record['log']}"]) == record["logSha256"], "archive-time tool readback differs")

    if repository:
        queried = list(dict.fromkeys([*mapping, *names]))
        blobs = git_blobs(repository, base, queried)
        new = set(added).intersection(mapping)
        require(len(new) == 3, "compiler overlay population differs")
        unchanged = []
        for name, digest in mapping.items():
            require(name in new and blobs[name] is None or blobs[name] is not None and sha(blobs[name]) == digest, f"base compiler input differs: {name}")
            if blobs[name] is not None:
                unchanged.append({"file": name, "sha256": digest})
        require(len(unchanged) == 1540 and aggregate(unchanged) == hosted["compilerInputMapSha256"] == reconciliation["compilerInputs"]["unchangedBaseAggregate"], "base compiler population differs")
        for row in source["sources"]:
            before = blobs[row["path"]] or b""
            identity(before, row["baseBytes"], row["baseSha256"], row["path"] + " base")
            after = apply_hunks(before, files[row["path"]])
            identity(after, row["bytes"], row["sha256"], row["path"])
    return {"payloads": len(expected), "sourcePaths": len(names), "vectors": 828, "operations": 20, "firstGate": {"passed": 803, "failed": 1, "ignored": 2}, "successfulGate": {"passed": 1505, "failed": 0, "ignored": 3}, "gitBaseChecked": repository is not None}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description="Verify archive bytes and evidence joins without executing compiler or scalar sources.")
    parser.add_argument("--repository", type=Path, help="also read committed base blobs and reconstruct the exact five source postimages")
    args = parser.parse_args()
    print(json.dumps(verify(Path(__file__).resolve().parent, args.repository.resolve() if args.repository else None)))
