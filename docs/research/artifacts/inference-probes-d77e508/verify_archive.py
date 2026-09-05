import argparse
import copy
import gzip
import hashlib
import io
import json
import re
import subprocess
from pathlib import Path, PurePosixPath


ROOT = Path(__file__).resolve().parent


def require(condition, message):
    if not condition:
        raise ValueError(message)


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        require(key not in result, f"duplicate JSON key: {key}")
        result[key] = value
    return result


def load(raw):
    return json.loads(raw, object_pairs_hook=unique_object)


def sha(raw):
    return hashlib.sha256(raw).hexdigest()


def safe_path(name):
    require(isinstance(name, str) and bool(name), "empty or non-string path")
    require("\\" not in name and ":" not in name, f"nonportable path: {name}")
    path = PurePosixPath(name)
    require(not path.is_absolute() and path.as_posix() == name, f"noncanonical path: {name}")
    require(all(part not in {"", ".", ".."} for part in name.split("/")), f"unsafe path: {name}")
    return path


def size(value):
    return type(value) is int and value >= 0


def valid_hash(value):
    return isinstance(value, str) and re.fullmatch("[0-9a-f]{64}", value) is not None


def inventory():
    manifest = load((ROOT / "archive.json").read_bytes())
    require(manifest["schemaVersion"] == 1, "unsupported archive schema")
    entries = manifest["files"]
    require(isinstance(entries, dict), "files must be an object")
    actual = set()
    for path in ROOT.rglob("*"):
        require(not path.is_symlink(), f"symlink: {path}")
        if path.is_file():
            actual.add(path.relative_to(ROOT).as_posix())
        else:
            require(path.is_dir(), f"nonregular path: {path}")
    require(actual == set(entries) | {"archive.json"}, "stored inventory membership differs")
    require("archive.json" not in entries, "manifest must not inventory itself")
    view = {}
    for name, entry in entries.items():
        safe_path(name)
        require(set(entry) == {"sha256", "bytes", "encoding", "originalPath", "originalSha256", "originalBytes"}, f"entry fields differ: {name}")
        require(valid_hash(entry["sha256"]) and valid_hash(entry["originalSha256"]), f"invalid hash: {name}")
        require(size(entry["bytes"]) and size(entry["originalBytes"]), f"invalid size: {name}")
        path = ROOT / name
        require(path.resolve().is_relative_to(ROOT), f"outside archive: {name}")
        stored = path.read_bytes()
        require(len(stored) == entry["bytes"] and sha(stored) == entry["sha256"], f"stored bytes differ: {name}")
        original_name = entry["originalPath"]
        safe_path(original_name)
        require(original_name not in view, f"duplicate original path: {original_name}")
        if entry["encoding"] == "identity":
            require(name == original_name, f"identity path differs: {name}")
            raw = stored
        else:
            require(entry["encoding"] == "gzip" and name == original_name + ".gz", f"invalid encoding: {name}")
            with gzip.GzipFile(fileobj=io.BytesIO(stored)) as stream:
                raw = stream.read(entry["originalBytes"] + 1)
        require(len(raw) == entry["originalBytes"] and sha(raw) == entry["originalSha256"], f"decoded bytes differ: {name}")
        view[original_name] = raw
    require(len(entries) == manifest["storedFiles"], "stored count differs")
    return manifest, view


def historical_manifest(view, name, count):
    entries = load(view["evidence/" + name])
    require(len(entries) == count, f"historical count differs: {name}")
    for path, expected in entries.items():
        safe_path(path)
        raw = view["evidence/" + path]
        require(len(raw) == expected["bytes"] and sha(raw) == expected["sha256"], f"historical payload differs: {path}")
    return entries


def filename_diagnostic(diagnostic):
    return diagnostic.get("code") == "noncanonical-name" and diagnostic.get("message", "").endswith("is not a canonical module filename (snake_case)")


def expand(payload, remove_filenames):
    result = []
    removed = 0
    for case in payload["cases"]:
        row = copy.deepcopy(case)
        row["tables"] = [copy.deepcopy(payload["tables"][i]) for i in case["tables"]]
        if remove_filenames:
            for table in row["tables"]:
                removed += sum(filename_diagnostic(d) for d in table["diagnostics"])
                table["diagnostics"] = [d for d in table["diagnostics"] if not filename_diagnostic(d)]
        result.append(row)
    return result, removed


def check_evidence(view, manifest):
    historical_manifest(view, "artifact-hashes.json", 44)
    original = historical_manifest(view, "artifact-hashes-canonical.json", 59)
    require({path for path in view if path.startswith("evidence/")} == {"evidence/" + path for path in original} | {"evidence/artifact-hashes-canonical.json"}, "evidence set differs from frozen inventory")
    summary = load(view["evidence/summary.json"])
    canonical_summary = load(view["evidence/canonical-parity-summary.json"])
    gate = load(view["evidence/gate.json"])
    require(gate["sourcesStable"] and gate["tests"] == {"groups": 65, "passed": 1492, "failed": 0, "ignored": 3}, "full gate result differs")
    for check in gate["checks"]:
        require(check["exitCode"] == 0 and check["logSha256"] == sha(view["evidence/" + check["name"] + ".log"]), "gate log or status differs")
    for generation in ["parity", "canonical"]:
        prefix = "evidence/" + generation + "/"
        require(view[prefix + "before.json"] == view[prefix + "after.json"], f"parity differs: {generation}")
        require(len(load(view[prefix + "before.json"])["cases"]) == 956, f"case count differs: {generation}")
        for label in ["before", "after"]:
            capture = load(view[prefix + label + "-capture.json"])
            require(capture["head"] == manifest["baseCommit"], "capture base differs")
            require(capture["exitCode"] == 0 and capture["sourceStable"], "capture failed or sources changed")
            for field, path in [("inputsSha256", "inputs.json"), ("harnessSha256", "harness.rs"), ("payloadSha256", label + ".json"), ("logSha256", label + ".log")]:
                require(capture[field] == sha(view[prefix + path]), f"capture hash differs: {generation}/{path}")
    for label in ["before", "after"]:
        old = load(view["evidence/parity/" + label + ".json"])
        new = load(view["evidence/canonical/" + label + ".json"])
        expanded_old, removed = expand(old, True)
        expanded_new, _ = expand(new, False)
        require(removed == 962 and expanded_old == expanded_new, "canonical correction changed other results")
        old_capture = load(view["evidence/parity/" + label + "-capture.json"])
        new_capture = load(view["evidence/canonical/" + label + "-capture.json"])
        require(old_capture["sourceHashes"] == new_capture["sourceHashes"], "capture source maps differ")
    old_inputs = load(view["evidence/parity/inputs.json"])
    new_inputs = load(view["evidence/canonical/inputs.json"])
    require(len(old_inputs) == len(new_inputs) == 956, "input counts differ")
    for old, new in zip(old_inputs, new_inputs):
        require(old["id"] == new["id"] and old["entry"] == new["entry"] and len(old["modules"]) == len(new["modules"]), "case identity differs")
        for old_module, new_module in zip(old["modules"], new["modules"]):
            require(all(old_module[key] == new_module[key] for key in ["name", "source", "sha256"]), "module source differs")
            require(old_module["path"] == new_module["sourcePath"], "source provenance differs")
            require(new_module["logical_path"] == new_module["name"] + ".wzi", "noncanonical logical filename")
            require(sha(new_module["source"].encode("utf-8")) == new_module["sha256"], "input source hash differs")
    review = load(view["reviews/probe-owner-readback.json"])
    require(review["summarySha256"] == sha(view["evidence/summary.json"]) and review["patchSha256"] == sha(view["evidence/frozen.patch"]), "original review binding differs")
    canonical_review = load(view["reviews/probe-canonical-readback.json"])
    require(canonical_review["payloadSha256"] == sha(view["evidence/canonical/after.json"]) == canonical_summary["payloadSha256"], "canonical review binding differs")
    source_map = load(view["evidence/source-hashes.json"])
    staged = load(view["staged-verification.json"])
    commit = load(view["commit-record.json"])
    require(commit["sourceCommit"] == manifest["sourceCommit"] and commit["baseCommit"] == manifest["baseCommit"] == summary["base"], "source commit identity differs")
    require(set(source_map) == set(staged["files"]) == set(commit["files"]) and len(source_map) == 13, "source path set differs")
    for path, expected in source_map.items():
        safe_path(path)
        if expected["beforeSha256"] is not None:
            require(sha(view["evidence/before/" + path]) == expected["beforeSha256"], f"base overlay differs: {path}")
        if expected["deleted"]:
            require("evidence/source/" + path not in view and staged["files"][path]["deleted"] and commit["files"][path]["deleted"], f"deletion differs: {path}")
        else:
            raw = view["evidence/source/" + path]
            require(sha(raw) == expected["sha256"] == staged["files"][path]["sha256"] == commit["files"][path]["sha256"], f"source overlay differs: {path}")
    return source_map, commit


def check_git(repository, view, source_map, commit):
    def git(*args):
        return subprocess.check_output(["git", *args], cwd=repository)

    require(git("rev-parse", commit["sourceCommit"] + "^{tree}").decode().strip() == commit["sourceTree"], "Git tree differs")
    require(git("rev-parse", commit["sourceCommit"] + "^").decode().strip() == commit["baseCommit"], "Git parent differs")
    changed = set(git("diff", "--name-only", commit["baseCommit"], commit["sourceCommit"]).decode().splitlines())
    require(changed == set(source_map), "Git changed paths differ")
    require(git("diff", "--binary", commit["baseCommit"], commit["sourceCommit"], "--", *source_map) == view["committed.patch"], "Git patch differs")
    for path, expected in source_map.items():
        if expected["beforeSha256"] is not None:
            require(git("show", commit["baseCommit"] + ":" + path) == view["evidence/before/" + path], f"Git base bytes differ: {path}")
        if expected["deleted"]:
            require(not git("ls-tree", "--name-only", commit["sourceCommit"], "--", path), f"Git deletion differs: {path}")
        else:
            require(git("show", commit["sourceCommit"] + ":" + path) == view["evidence/source/" + path], f"Git source bytes differ: {path}")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--git-root", type=Path)
    parser.add_argument("--restore-evidence", type=Path)
    args = parser.parse_args()
    manifest, view = inventory()
    source_map, commit = check_evidence(view, manifest)
    if args.git_root is not None:
        check_git(args.git_root, view, source_map, commit)
    if args.restore_evidence is not None:
        destination = args.restore_evidence.resolve()
        require(not destination.exists(), "restore destination already exists")
        require(not destination.is_relative_to(ROOT), "restore destination is inside the immutable archive")
        destination.mkdir(parents=True)
        for name, raw in view.items():
            if name.startswith("evidence/"):
                path = destination / name.removeprefix("evidence/")
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(raw)
    print(json.dumps({"storedFilesVerified": len(manifest["files"]), "evidenceFilesRestorable": 60, "sourcePathsVerified": len(source_map), "canonicalCases": 956, "canonicalBeforeAfterIdentical": True, "gitObjectsVerified": args.git_root is not None, "sourceCommit": manifest["sourceCommit"]}, indent=2))


if __name__ == "__main__":
    main()
