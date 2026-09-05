import argparse
import hashlib
import json
from pathlib import Path, PurePosixPath
import re
import subprocess


def require(condition, message):
    if not condition:
        raise ValueError(message)


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        require(key not in result, f"duplicate JSON key: {key}")
        result[key] = value
    return result


def read_json(path):
    return json.loads(path.read_bytes(), object_pairs_hook=unique_object)


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def local_file(root, name):
    path = PurePosixPath(name)
    require(
        name == path.as_posix()
        and not path.is_absolute()
        and bool(path.parts)
        and all(part not in (".", "..") for part in path.parts)
        and "\\" not in name
        and ":" not in name,
        f"invalid relative path: {name}",
    )
    result = root / name
    require(result.resolve().is_relative_to(root.resolve()), f"escaped path: {name}")
    for parent in (result, *result.parents):
        if parent == root:
            break
        require(not parent.is_symlink(), f"symlink: {name}")
        require(not getattr(parent, "is_junction", lambda: False)(), f"junction: {name}")
    return result


def check_file(root, name, record):
    path = local_file(root, name)
    require(path.is_file(), f"missing file: {name}")
    data = path.read_bytes()
    require(len(data) == record["bytes"], f"byte count differs: {name}")
    require(sha256(data) == record["sha256"], f"SHA256 differs: {name}")
    return data


def verify_inventory(root):
    inventory_path = root / "archive.json"
    require(not inventory_path.is_symlink(), "symlink inventory")
    manifest = read_json(inventory_path)
    require(manifest["schemaVersion"] == 1, "unsupported inventory schema")
    expected = manifest["files"]
    actual = set()
    for path in root.rglob("*"):
        name = path.relative_to(root).as_posix()
        local_file(root, name)
        if path.is_file() and path != inventory_path:
            actual.add(name)
    require(actual == set(expected), f"inventory differs: extra={sorted(actual - set(expected))}, missing={sorted(set(expected) - actual)}")
    for name, record in expected.items():
        check_file(root, name, record)
    encoded = json.dumps(expected, sort_keys=True, separators=(",", ":")).encode()
    require(sha256(encoded) == manifest["payloadInventorySha256"], "inventory aggregate differs")
    require(sum(record["bytes"] for record in expected.values()) == manifest["payloadBytes"], "payload total differs")
    return manifest


def input_digest(rows):
    digest = hashlib.sha256()
    for row in rows:
        digest.update(json.dumps(row, sort_keys=True).encode())
    return digest.hexdigest()


def verify_evidence(root):
    inputs = read_json(root / "canonical/git-source-map.json")
    proof = read_json(root / "git-input-verification.json")
    build = read_json(root / "canonical/release-build.json")
    gate = read_json(root / "rust-gate/gate.json")
    require(inputs == read_json(root / "rust-gate/compiler-inputs-before.json"), "gate source map differs")
    require(inputs == build["compiler_inputs"], "build source map differs")
    require(input_digest(inputs["files"]) == inputs["sha256"], "compiler input aggregate differs")
    names = [row["file"] for row in inputs["files"]]
    require(len(names) == len(set(names)) == proof["fileCount"] == 1533, "compiler input population differs")
    require(names == [row["file"] for row in proof["objects"]], "Git proof population differs")
    require(sum(row["bytes"] for row in proof["objects"]) == proof["totalBlobBytes"] == 4821641, "Git byte total differs")
    require(proof["sourceMapSha256"] == sha256((root / "canonical/git-source-map.json").read_bytes()), "Git proof source map differs")
    require(proof["commit"] == gate["head"] == build["git_head"]["stdout"].strip(), "source commits differ")
    require(build["build"]["exit"] == 0 and build["source_binding"] == "built-from-recorded-inputs", "release build failed or unattested")
    require(gate["compilerInputsStable"] is True, "gate inputs unstable")
    for check in gate["checks"]:
        require(check["exitCode"] == 0, f"gate failed: {check['name']}")
        require(sha256((root / f"rust-gate/{check['name']}.log").read_bytes()) == check["logSha256"], "gate log identity differs")
    counts = re.findall(rb"test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored", (root / "rust-gate/test.log").read_bytes())
    totals = dict(zip(("passed", "failed", "ignored"), (sum(int(row[i]) for row in counts) for i in range(3))))
    require(totals == gate["tests"] == {"passed": 1485, "failed": 0, "ignored": 3}, "Rust test totals differ")
    require(len(counts) == 65, "Rust summary count differs")
    normalization = read_json(root / "canonical/normalization.json")
    by_name = {row["file"]: row["sha256"] for row in inputs["files"]}
    for change in normalization["changes"]:
        before = local_file(root / "canonical", change["path"]).read_bytes()
        require(sha256(before) == change["beforeSha256"], "normalization original differs")
        require(sha256(before.replace(b"\r\n", b"\n")) == change["gitBlobSha256"] == by_name[change["path"]], "normalization changed more than CRLF")
    return inputs, proof, build


def verify_git(repository, inputs, proof):
    commit = proof["commit"]
    tracked = subprocess.run(["git", "-C", str(repository), "ls-tree", "-r", "--name-only", commit], capture_output=True, check=True).stdout.decode().splitlines()
    selected = {
        name for name in tracked
        if name in ("Cargo.toml", "Cargo.lock", "rust-toolchain", "rust-toolchain.toml", "build.rs")
        or name.startswith(".cargo/")
        or (name.startswith("crates/") and "target" not in PurePosixPath(name).parts)
    }
    require(selected == {row["file"] for row in inputs["files"]}, "committed compiler input population differs")
    requests = b"".join(f"{commit}:{row['file']}\n".encode() for row in inputs["files"])
    data = subprocess.run(["git", "-C", str(repository), "cat-file", "--batch"], input=requests, capture_output=True, check=True).stdout
    offset = 0
    for expected, recorded in zip(inputs["files"], proof["objects"]):
        end = data.index(b"\n", offset)
        header = data[offset:end].decode().split()
        require(len(header) == 3 and header[1] == "blob", f"missing Git blob: {expected['file']}")
        size = int(header[2])
        payload = data[end + 1:end + 1 + size]
        offset = end + size + 2
        require(header[0] == recorded["blob"] and size == recorded["bytes"], "Git object identity differs")
        require(sha256(payload) == expected["sha256"], f"Git source differs: {expected['file']}")
    require(offset == len(data), "unconsumed Git batch output")


def verify_references(root, repository):
    references = read_json(root / "references.json")
    for record in references["files"]:
        check_file(repository, record["path"], record)
    run = read_json(repository / references["run"])
    require(run["complete"] and run["binary_stable"] and run["compiler_inputs_stable"], "run incomplete or unstable")
    require(run["timeout"] == 120 and len(run["records"]) == 82, "run population or budget differs")
    require(run["provenance"]["compiler_inputs"] == read_json(root / "canonical/git-source-map.json"), "run compiler identity differs")
    build = read_json(root / "canonical/release-build.json")
    require(run["provenance"]["binary"]["sha256"] == build["binary"]["sha256"], "run binary identity differs")
    total = 0
    paths = []
    for record in run["records"]:
        name = f"{record['dir']}/{record['file']}"
        paths.append(name)
        source = local_file(repository / "evals/leetcode", name).read_bytes()
        require(sha256(source) == record["source_sha256"], f"current audit source differs: {name}")
        require(record["outcome"] == "pass" and record["source_stable"], f"file failed or unstable: {name}")
        for step in record["steps"].values():
            require(step["exit"] == 0 and not step["timeout"] and not step["panic"] and step["error"] is None, f"step failed: {name}")
        vm = record["steps"]["test_vm"]["parsed"]
        tw = record["steps"]["test_tw"]["parsed"]
        require(vm == tw and all(test["passed"] for test in vm), f"backend results differ: {name}")
        require(len(vm) == record["test_count"], f"test count differs: {name}")
        total += len(vm)
    require(paths == run["selection"] and len(set(paths)) == 82 and total == 390, "selected tests differ")
    for row in run["harness"]["files"]:
        require(sha256(local_file(repository, row["file"]).read_bytes()) == row["sha256"], f"current harness differs: {row['file']}")
    require(input_digest(run["harness"]["files"]) == run["harness"]["sha256"], "harness aggregate differs")
    return len(references["files"])


def main():
    parser = argparse.ArgumentParser(description="Verify this archive without executing compiler or candidate code.")
    parser.add_argument("--repository", type=Path, help="also verify committed Git blobs, linked records and current audit/harness sources")
    parser.add_argument("--binary", type=Path, help="also hash the retained release executable; never executes it")
    args = parser.parse_args()
    root = Path(__file__).resolve().parent
    manifest = verify_inventory(root)
    inputs, proof, build = verify_evidence(root)
    external = None
    if args.repository:
        verify_git(args.repository.resolve(), inputs, proof)
        external = verify_references(root, args.repository.resolve())
    if args.binary:
        require(sha256(args.binary.read_bytes()) == build["binary"]["sha256"], "binary SHA256 differs")
    print(json.dumps({"archiveFiles": len(manifest["files"]), "compilerInputs": len(inputs["files"]), "gitAndLinkedRecordsChecked": external is not None, "linkedRecords": external, "binaryChecked": args.binary is not None}))


if __name__ == "__main__":
    main()
