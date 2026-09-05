"""Retain source bytes while replacing mutable audit status headers."""

import argparse
import hashlib
import json
from pathlib import Path


DIRECTORY = Path(__file__).resolve().parent
ROOT = DIRECTORY.parents[3]
PROBLEMS = ROOT / "evals/leetcode/problems"
CATALOG_SHA256 = "5a0c59b1dfb2faf1df56a462bc879c03c4d8c2d6f21b4be5b54019c9d199f825"
VERIFICATION = b"// Verification: source-bound records are retained in ../results/."
GAPS = {
    21: b"// Gap: original node-splicing behavior remains unverified.",
    98: b"// Gap: required 10000-node chain coverage is missing.",
    104: b"// Gap: the primary recursive solution omits the full-depth assertion.",
    206: b"// Gap: required recursive 5000-node coverage is missing.",
    271: b"// Gap: the original problem contract remains unverified.",
}


def digest(data):
    return hashlib.sha256(data).hexdigest()


def transform(name, data):
    lines = data.splitlines(keepends=True)
    positions = []
    for index, line in enumerate(lines):
        if line.strip() and not line.lstrip().startswith(b"//"):
            break
        if line.startswith(b"// Status:"):
            positions.append(index)
    if len(positions) != 1:
        raise ValueError(f"{name}: expected exactly one leading standalone Status line")
    position = positions[0]
    removed = lines[position]
    ending = removed[len(removed.rstrip(b"\r\n")) :]
    if ending not in (b"\n", b"\r\n", b"\r"):
        raise ValueError(f"{name}: status line needs one existing line ending")
    replacements = [VERIFICATION + ending]
    problem_id = int(name[2:6])
    if problem_id in GAPS:
        replacements.append(GAPS[problem_id] + ending)
    changed = lines[:position] + replacements + lines[position + 1 :]
    remaining_before = b"".join(lines[:position] + lines[position + 1 :])
    remaining_after = b"".join(changed[:position] + changed[position + len(replacements) :])
    if remaining_before != remaining_after:
        raise ValueError(f"{name}: a byte outside the replaced header changed")
    after = b"".join(changed)
    return after, {
        "id": problem_id,
        "file": f"problems/{name}",
        "archive": f"before/{name}",
        "before_sha256": digest(data),
        "after_sha256": digest(after),
        "before_bytes": len(data),
        "after_bytes": len(after),
        "removed_line_number": position + 1,
        "removed_line": removed.decode("utf-8"),
        "replacement_lines": [line.decode("utf-8") for line in replacements],
        "remaining_file_bytes_equal": True,
        "remaining_file_bytes": len(remaining_before),
        "remaining_file_sha256": digest(remaining_before),
    }


def apply():
    record_path = DIRECTORY / "transform.json"
    backup = DIRECTORY / "before"
    if record_path.exists() or backup.exists():
        raise ValueError("Archive or transform record already exists; use --verify")
    files = sorted(PROBLEMS.glob("*.wzi"))
    if len(files) != 72:
        raise ValueError("Expected exactly 72 problem source files")
    catalog = (PROBLEMS / "catalog.json").read_bytes()
    if digest(catalog) != CATALOG_SHA256:
        raise ValueError("The original catalog hash changed")
    changes = []
    for path in files:
        before = path.read_bytes()
        after, row = transform(path.name, before)
        changes.append((path, before, after, row))
    backup.mkdir()
    for path, before, _, _ in changes:
        (backup / path.name).write_bytes(before)
    for path, before, after, _ in changes:
        if path.read_bytes() != before:
            raise ValueError(f"{path.name}: source changed after preflight")
        path.write_bytes(after)
    if (PROBLEMS / "catalog.json").read_bytes() != catalog:
        raise ValueError("The catalog changed during transformation")
    record = {
        "tag": "WZAUDIT",
        "schema": 1,
        "kind": "source-header-only-transformation",
        "date": "2026-09-05",
        "source_files": len(changes),
        "script": "transform.py",
        "script_sha256": digest(Path(__file__).read_bytes()),
        "replacement": VERIFICATION.decode("utf-8"),
        "catalog": {
            "file": "problems/catalog.json",
            "entries": 150,
            "before_sha256": CATALOG_SHA256,
            "after_sha256": digest((PROBLEMS / "catalog.json").read_bytes()),
            "bytes_unchanged": True,
        },
        "verification": {
            "source_execution": "not-run",
            "formatting": "not-run",
            "compiler_or_harness_execution": "not-run",
            "independent_review": "pending",
            "execution_pass_credit": 0,
            "independent_review_credit": 0,
        },
        "limits": [
            "This record proves only the specified source-header byte transformation.",
            "Every prior source is archived exactly; old reviews and runs remain immutable.",
            "Prior source hashes no longer match these files. This transform confers no review or runtime credit.",
            "All bytes outside the replaced Status lines and the five added Gap lines remain identical.",
        ],
        "records": [row for _, _, _, row in changes],
    }
    record_path.write_text(json.dumps(record, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    verify()


def verify():
    record = json.loads((DIRECTORY / "transform.json").read_text(encoding="utf-8"))
    if digest(Path(__file__).read_bytes()) != record["script_sha256"]:
        raise ValueError("The retained transformation script changed")
    names = {Path(row["file"]).name for row in record["records"]}
    if len(names) != 72 or names != {path.name for path in PROBLEMS.glob("*.wzi")}:
        raise ValueError("The source file population changed")
    if names != {path.name for path in (DIRECTORY / "before").glob("*.wzi")}:
        raise ValueError("The archived source population changed")
    for row in record["records"]:
        before = (DIRECTORY / row["archive"]).read_bytes()
        after, expected = transform(Path(row["file"]).name, before)
        if row != expected:
            raise ValueError(f"{row['file']}: the byte transformation record differs")
        if (ROOT / "evals/leetcode" / row["file"]).read_bytes() != after:
            raise ValueError(f"{row['file']}: current bytes differ from the exact transformation")
    if digest((PROBLEMS / "catalog.json").read_bytes()) != CATALOG_SHA256:
        raise ValueError("The catalog hash changed")
    print("Verified 72 exact archives and header-only transformations; catalog unchanged.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--apply", action="store_true")
    mode.add_argument("--verify", action="store_true")
    options = parser.parse_args()
    apply() if options.apply else verify()
