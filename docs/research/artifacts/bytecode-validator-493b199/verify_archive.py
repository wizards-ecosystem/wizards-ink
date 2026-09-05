import argparse
import gzip
import hashlib
import json
import re
import subprocess
import tempfile
from pathlib import Path, PurePosixPath


BASE = "493b1996913a2d3c964a425b8e915bf53c929bb1"
PATCH = "13cb34aeaed3b7634731d93702eb78dad162673896b12164c88e2671310a3733"
SOURCES = {
    "crates/wizc/src/interp/mod.rs",
    "crates/wizc/src/vm/compile.rs",
    "crates/wizc/src/vm/mod.rs",
    "crates/wizc/src/vm/verify.rs",
    "crates/wizc/src/vm/verify/tests.rs",
}
RAW_TEST = "crates/wizc/src/vm/verify/tests.rs"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        require(key not in result, f"duplicate JSON key: {key}")
        result[key] = value
    return result


def read_json(data):
    return json.loads(data.decode("utf-8-sig"), object_pairs_hook=unique_object)


def portable_path(name):
    require(isinstance(name, str), "path must be a string")
    path = PurePosixPath(name)
    require(
        re.fullmatch(r"[A-Za-z0-9_./-]+", name) is not None
        and not path.is_absolute()
        and path.as_posix() == name
        and all(part not in ("", ".", "..") for part in path.parts),
        f"nonportable archive path: {name}",
    )
    return name


def git(repo, *args):
    return subprocess.check_output(["git", "-C", str(repo), *args])


def counts(log):
    rows = re.findall(
        rb"(?m)^test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored;",
        log,
    )
    return {
        "groups": len(rows),
        "passed": sum(int(row[0]) for row in rows),
        "failed": sum(int(row[1]) for row in rows),
        "ignored": sum(int(row[2]) for row in rows),
    }


def verify(root, repo):
    manifest_bytes = (root / "archive.json").read_bytes()
    manifest = read_json(manifest_bytes)
    require(
        set(manifest) == {"schema", "kind", "base", "patchSha256", "files", "logicalFiles"}
        and manifest["schema"] == 1
        and manifest["kind"] == "bytecode-validator"
        and manifest["base"] == BASE
        and manifest["patchSha256"] == PATCH,
        "unexpected archive identity/schema",
    )
    files = manifest["files"]
    paths = {portable_path(name) for name in files}
    require(len({name.casefold() for name in paths}) == len(paths), "case-colliding paths")
    actual = set()
    for path in root.rglob("*"):
        require(not path.is_symlink(), f"archive symlink: {path}")
        if path.is_file():
            actual.add(path.relative_to(root).as_posix())
    require(actual == paths | {"archive.json"}, "actual archive file inventory differs")
    decoded = {}
    for name, row in files.items():
        require(
            set(row) == {"sha256", "bytes", "encoding", "decodedSha256", "decodedBytes"},
            f"unexpected inventory row: {name}",
        )
        stored = (root / name).read_bytes()
        require(len(stored) == row["bytes"] and digest(stored) == row["sha256"], name)
        require(row["encoding"] in ("identity", "gzip"), f"unknown encoding: {name}")
        data = gzip.decompress(stored) if row["encoding"] == "gzip" else stored
        require(
            len(data) == row["decodedBytes"] and digest(data) == row["decodedSha256"],
            f"decoded bytes differ: {name}",
        )
        decoded[name] = data
    logical = {
        portable_path(name): decoded[portable_path(stored)]
        for name, stored in manifest["logicalFiles"].items()
    }
    require(
        set(files) - set(manifest["logicalFiles"].values())
        == {"README.md", "verify_archive.py", "pack_archive.py"},
        "unreferenced payload or missing archive support file",
    )
    identity = read_json(logical["source-identity.json"])
    require(identity["base"] == BASE and set(identity["files"]) == SOURCES, "source scope")
    require(identity["patchSha256"] == digest(logical["reviewed.patch"]) == PATCH, "patch identity")

    base_paths = set(git(repo, "ls-tree", "-r", "--name-only", BASE).decode().splitlines())
    require(len(base_paths) == 3139, "unexpected base population")
    final_inputs = None
    records = {}
    for label in ("focused", "focused-v2", "focused-final", "full"):
        record = read_json(logical[f"{label}.json"])
        before = read_json(logical[f"{label}-inputs-before.json"])
        after = read_json(logical[f"{label}-inputs-after.json"])
        require(record["head"] == BASE, f"wrong gate base: {label}")
        require(record["inputsStable"] is True and before == after, f"unstable inputs: {label}")
        require(len(before) == record["inputCount"] == 3141, f"input count: {label}")
        require(set(before) == base_paths | SOURCES, f"input population: {label}")
        require(
            all(isinstance(value, str) and re.fullmatch(r"[a-f0-9]{64}", value) for value in before.values()),
            f"input hash encoding: {label}",
        )
        for command in record["commands"]:
            require(digest(logical[command["log"]]) == command["logSha256"], "gate log identity")
        records[label] = record
        if label == "full":
            final_inputs = before
    require([row["exit"] for row in records["focused"]["commands"]] == [101], "initial author failure")
    for label in ("focused-v2", "focused-final", "full"):
        require(all(row["exit"] == 0 for row in records[label]["commands"]), f"gate exit: {label}")
    require(
        [row["argv"] for row in records["full"]["commands"]]
        == [["cargo", "fmt", "--all"],
            ["cargo", "clippy", "--all-targets", "--locked", "--", "-D", "warnings"],
            ["cargo", "test", "--locked"]],
        "full gate command sequence",
    )
    require(counts(logical["focused-v2-0.log"]) == {"groups": 1, "passed": 6, "failed": 0, "ignored": 0}, "first focused pass")
    summary = read_json(logical["validation-summary.json"])
    full_counts = counts(logical["full-2.log"])
    require(full_counts == {"groups": 65, "passed": 1510, "failed": 0, "ignored": 3}, "full test recount")
    require({key: summary["full"][key] for key in full_counts} == full_counts, "summary recount")
    require(summary["full"]["gateSha256"] == digest(logical["full.json"]), "summary gate identity")
    require(summary["base"] == BASE and summary["sourcePaths"] == 5 and summary["newUnitTests"] == 7, "summary scope")
    require(summary["patchSha256"] == PATCH, "summary patch identity")
    for name, expected in summary["focusedBeforeFixtureOnlyCorrection"].items():
        require(counts(logical[name]) == expected, f"focused test recount: {name}")

    patch = logical["reviewed.patch"]
    sections = re.findall(rb"(?m)^diff --git a/([^\r\n ]+) b/([^\r\n ]+)$", patch)
    require(len(sections) == 5 and all(a == b for a, b in sections), "patch path pairs")
    require({a.decode() for a, _ in sections} == SOURCES, "patch path scope")
    with tempfile.TemporaryDirectory(prefix="wizzy-bytecode-archive-") as directory:
        scratch = Path(directory).resolve()
        require(scratch.parent == Path(tempfile.gettempdir()).resolve(), "temporary directory scope")
        for name, row in identity["files"].items():
            if "baseBlobSha256" in row:
                data = git(repo, "show", f"{BASE}:{name}")
                require(digest(data) == row["baseBlobSha256"], f"base source: {name}")
                path = scratch / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(data)
            else:
                require(name not in base_paths, f"new source existed at base: {name}")
        patch_path = scratch / "change.patch"
        patch_path.write_bytes(patch)
        for args in (("--check",), ()):
            subprocess.run(
                ["git", "-c", "core.autocrlf=false", "apply", *args, str(patch_path)],
                cwd=scratch, check=True, capture_output=True,
            )
        for name, row in identity["files"].items():
            postimage = (scratch / name).read_bytes()
            require(digest(postimage) == row["lfSha256"], f"patch postimage: {name}")
            raw = logical[f"source/{RAW_TEST}"] if name == RAW_TEST else postimage
            require(raw.replace(b"\r\n", b"\n") == postimage, f"newline reconstruction: {name}")
            require(digest(raw) == row["sha256"] and len(raw) == row["bytes"], f"raw source: {name}")
            require(final_inputs[name] == row["sha256"], f"test-time source join: {name}")
        test_source = (scratch / RAW_TEST).read_text(encoding="utf-8")
        require(len(re.findall(r"(?m)^#\[test\]$", test_source)) == 7, "new unit test count")
    audit = read_json(logical["baseline-audit-inputs.json"])
    for name, expected in audit.items():
        require(digest(git(repo, "show", f"{BASE}:{portable_path(name)}")) == expected, f"audit base join: {name}")
    return {
        "archiveSha256": digest(manifest_bytes),
        "storedFiles": len(files),
        "logicalEvidenceFiles": len(logical),
        "sourceJoins": 5,
        "stableInputMaps": 4,
        "fullGate": full_counts,
        "scope": "493b199 plus isolated validator only; original raw owner gate",
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--repo", type=Path, default=Path(__file__).resolve().parents[4])
    args = parser.parse_args()
    print(json.dumps(verify(Path(__file__).resolve().parent, args.repo.resolve()), indent=2))
