import argparse
import gzip
import hashlib
import json
from pathlib import Path


BASE = "493b1996913a2d3c964a425b8e915bf53c929bb1"
PATCH = "13cb34aeaed3b7634731d93702eb78dad162673896b12164c88e2671310a3733"
RAW_TEST = "source/crates/wizc/src/vm/verify/tests.rs"


def digest(data):
    return hashlib.sha256(data).hexdigest()


def pack(source, destination):
    names = [
        "baseline-audit-inputs.json", "focused-commands.json", "focused-final-commands.json",
        "full-commands.json", "prepare-evidence.py", "review.md", "reviewed.patch", "run.py",
        "source-identity.json", "validation-summary.json", RAW_TEST,
    ]
    for label, logs in (("focused", 1), ("focused-v2", 1), ("focused-final", 2), ("full", 3)):
        names += [f"{label}.json", f"{label}-inputs-before.json", f"{label}-inputs-after.json"]
        names += [f"{label}-{index}.log" for index in range(logs)]
    identity = json.loads((source / "source-identity.json").read_bytes())
    if identity["base"] != BASE or digest((source / "reviewed.patch").read_bytes()) != PATCH:
        raise ValueError("unexpected source evidence identity")
    files = {}
    logical = {}
    interned = {}

    def store(name, raw, compressed):
        encoding = "gzip" if compressed else "identity"
        stored = gzip.compress(raw, mtime=0) if compressed else raw
        path = destination / name
        path.parent.mkdir(parents=True, exist_ok=True)
        if path.exists() and path.read_bytes() != stored:
            raise ValueError(f"refusing changed existing payload: {name}")
        path.write_bytes(stored)
        files[name] = {
            "sha256": digest(stored), "bytes": len(stored), "encoding": encoding,
            "decodedSha256": digest(raw), "decodedBytes": len(raw),
        }

    for name in sorted(names):
        raw = (source / name).read_bytes()
        compressed = name.endswith(".log") or "-inputs-" in name or name == RAW_TEST
        key = (digest(raw), compressed)
        if key not in interned:
            stored_name = f"payload/{name}" + (".gz" if compressed else "")
            store(stored_name, raw, compressed)
            interned[key] = stored_name
        logical[name] = interned[key]
    for name in ("README.md", "verify_archive.py", "pack_archive.py"):
        store(name, (destination / name).read_bytes(), False)
    manifest = {
        "schema": 1, "kind": "bytecode-validator", "base": BASE, "patchSha256": PATCH,
        "files": dict(sorted(files.items())), "logicalFiles": dict(sorted(logical.items())),
    }
    data = (json.dumps(manifest, indent=2) + "\n").encode()
    (destination / "archive.json").write_bytes(data)
    return {"archiveSha256": digest(data), "storedFiles": len(files), "logicalEvidenceFiles": len(logical)}


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("evidence", type=Path)
    args = parser.parse_args()
    print(json.dumps(pack(args.evidence.resolve(), Path(__file__).resolve().parent), indent=2))
