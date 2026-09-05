from pathlib import Path
import collections
import datetime
import gzip
import json
import subprocess

from integrity import aggregate, apply_hunks, git_blobs, identity, patch_files, read_json, require, sha

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[3]
TARGET = ROOT / "target/memory-oracle-combined-7ae3565"
BASE = "7ae3565d3df32b781980f3793d98694a20127b96"
PARENT = "ea4c11bbb8ff309f60d86b6d34ee1cb0f25fbd6b"
COMPONENT = ROOT / "docs/research/artifacts/memory-oracle-7ae3565"
PREVIOUS = ROOT / "docs/research/artifacts/semantic-oracles-combined-493b199"


def write(name, value):
    (HERE / name).write_bytes((json.dumps(value, indent=2, ensure_ascii=False) + "\n").encode())


def file_ref(path, encoding="identity"):
    stored = path.read_bytes()
    raw = gzip.decompress(stored) if encoding == "gzip" else stored
    return {"kind": "file", "path": path.relative_to(ROOT).as_posix(), "encoding": encoding,
            "sha256": sha(raw), "bytes": len(raw), "stored_sha256": sha(stored), "stored_bytes": len(stored)}


def retain(raw):
    compressed = gzip.compress(raw, mtime=0)
    encoding = "gzip" if len(compressed) < len(raw) else "identity"
    stored = compressed if encoding == "gzip" else raw
    name = "payload/" + sha(raw) + (".gz" if encoding == "gzip" else ".raw")
    path = HERE / name
    path.parent.mkdir(exist_ok=True)
    if path.exists():
        require(path.read_bytes() == stored, "existing retained object differs")
    else:
        path.write_bytes(stored)
    return {"kind": "local", "path": name, "encoding": encoding, "sha256": sha(raw), "bytes": len(raw),
            "stored_sha256": sha(stored), "stored_bytes": len(stored)}


require(not (HERE / "composition.json").exists(), "assembly is one-time")
component_raw = (COMPONENT / "archive.json").read_bytes()
require(sha(component_raw) == "e10136520fb0ebeae998cf6167a2f70697b353c403d6f5b3ac85a74976520706", "accepted component inventory")
component = read_json(component_raw)
component_files = {}
known = {}
for name, item in component["files"].items():
    ref = file_ref(COMPONENT / item["storage"], item["encoding"])
    require((ref["sha256"], ref["bytes"], ref["stored_sha256"], ref["stored_bytes"]) ==
            (item["sha256"], item["bytes"], item["storedSha256"], item["storedBytes"]), "component payload identity")
    component_files[name] = ref
    known.setdefault(ref["sha256"], ref)
previous_inventory = read_json((PREVIOUS / "archive.json").read_bytes())
for name, item in previous_inventory["files"].items():
    ref = file_ref(PREVIOUS / name, item["encoding"])
    require((ref["sha256"], ref["bytes"]) == (item["rawSha256"], item["rawBytes"]), "preceding packet payload identity")
    known.setdefault(ref["sha256"], ref)

external_names = [
    "evals/leetcode/results/memory-oracle-reviewed82-2026-09-05.json",
    "evals/leetcode/results/memory-oracle-7ae3565-manifest.json",
    "evals/leetcode/results/memory-oracle-7ae3565-reconciliation.md",
    "evals/leetcode/results/oracles-combined-493b199-manifest.json",
    "evals/leetcode/results/oracles-combined-493b199-reconciliation.md",
]
external = {name: file_ref(ROOT / name) for name in external_names}
known.update({ref["sha256"]: ref for ref in external.values()})
logical = {}
for path in sorted(TARGET.rglob("*")):
    if not path.is_file() or "audit-independent-inputs" in path.parts:
        continue
    name = path.relative_to(TARGET).as_posix()
    raw = path.read_bytes()
    logical[name] = known.get(sha(raw)) or retain(raw)

original_map = read_json((TARGET / "audit-independent-inputs.json").read_bytes())
snapshots = original_map["inputs"]
require(len(snapshots) == 143, "frozen snapshot population")
blobs = git_blobs(ROOT, BASE, [item["path"] for item in snapshots])
bindings = []
objects = set()
for item in snapshots:
    stored = (TARGET / item["stored"]).read_bytes()
    require(sha(stored) == item["stored_sha256"], "original snapshot compressed identity")
    raw = gzip.decompress(stored)
    identity(raw, item["bytes"], item["sha256"], item["path"])
    objects.add(item["stored"])
    if item["path"].startswith("target/memory-oracle-combined-7ae3565/"):
        binding = {"kind": "logical", "name": item["path"].split("target/memory-oracle-combined-7ae3565/", 1)[1]}
    elif item["path"] == "evals/leetcode/problems/manifest.json":
        binding = external["evals/leetcode/results/memory-oracle-7ae3565-manifest.json"]
    elif item["path"] == "evals/leetcode/results/reconciliation.md":
        binding = external["evals/leetcode/results/memory-oracle-7ae3565-reconciliation.md"]
    elif blobs[item["path"]] is not None and sha(blobs[item["path"]]) == item["sha256"]:
        binding = {"kind": "git", "commit": BASE, "path": item["path"], "sha256": item["sha256"], "bytes": item["bytes"]}
    else:
        binding = known.get(sha(raw)) or retain(raw)
    bindings.append({"original": item, "reconstruction": binding})
require(len(objects) == 139, "frozen snapshot object population")

compiler = read_json((TARGET / "full-gate/compiler-inputs-before.json").read_bytes())
require(aggregate(compiler["files"]) == compiler["sha256"], "compiler aggregate")
base_blobs = git_blobs(ROOT, BASE, [row["file"] for row in compiler["files"]])
imported = read_json((TARGET / "import.json").read_bytes())
patch_ref = component_files["accepted.patch"]
patch = gzip.decompress((ROOT / patch_ref["path"]).read_bytes())
patches = patch_files(patch)
overlay = []
for row in compiler["files"]:
    name = row["file"]
    before = base_blobs[name]
    if before is not None and sha(before) == row["sha256"]:
        continue
    require(name in patches, "unowned compiler overlay")
    after = apply_hunks(before or b"", patches[name])
    require(sha(after) == row["sha256"], "memory patch postimage")
    overlay.append({"file": name, "kind": "added" if before is None else "modified",
                    "base_sha256": sha(before) if before is not None else None, "sha256": sha(after), "bytes": len(after)})
require(len(overlay) == len(patches) == 5 and collections.Counter(x["kind"] for x in overlay) == {"modified": 2, "added": 3}, "compiler overlay shape")
require({x["file"]: x["sha256"] for x in overlay} == {x["file"]: x["rootSha256"] for x in imported["files"]}, "imported exact source identities")
parent_paths = subprocess.check_output(["git", "diff", "--name-only", BASE, PARENT], cwd=ROOT).decode().splitlines()
require(parent_paths == ["conclave_needs.md"], "parent movement scope")

manifest = read_json((ROOT / external_names[1]).read_bytes())
historical = {}
for problem in manifest["problems"]:
    for observation in problem["verification"]["observations"]:
        path = "evals/leetcode/" + observation["run"]
        if path == external_names[0]:
            continue
        historical[path] = observation["run_sha256"]
history_blobs = git_blobs(ROOT, BASE, sorted(historical))
history = []
for name, digest in sorted(historical.items()):
    raw = history_blobs[name]
    require(raw is not None and sha(raw) == digest, "historical Git run identity")
    history.append({"kind": "git", "commit": BASE, "path": name, "sha256": digest, "bytes": len(raw)})

composition = {
    "schema": 1, "base": BASE, "assembledUtc": datetime.datetime.now(datetime.UTC).isoformat(),
    "scope": "Root memory-oracle composition only; original records are immutable. Every raw readback snapshot has an explicit reconstruction; original gzip storage identifiers remain historical transport metadata.",
    "parentMovement": {"headAtIndependentReadback": PARENT, "changedPathsFromBase": parent_paths, "compilerInputsAffected": False},
    "components": {"memory": file_ref(COMPONENT / "archive.json"), "precedingCombined": file_ref(PREVIOUS / "archive.json")},
    "memoryPatch": patch_ref,
    "compiler": {"count": 1551, "sha256": compiler["sha256"], "unchangedBase": 1546, "overlay": overlay},
    "logicalFiles": logical, "externalAudit": external, "historicalRuns": history,
    "snapshotReconstruction": bindings,
    "originalSnapshotValidationAtAssembly": {"logicalInputs": 143, "storedObjects": 139, "allStoredAndDecodedHashesVerified": True,
        "storageBoundary": "Exact decoded bytes are reconstructed. Original gzip bytes need not be regenerated or retained; their original recorded hashes are untouched in the retained input inventory."},
    "memoryCaptureJoins": {name: component_files["full-01/observations/" + name] for name in ("coverage.json", "expected-before.json", "observations.json")},
    "coreCaptureJoin": file_ref(PREVIOUS / "packet/full-gate/core-observations.json.gz", "gzip"),
    "helperProvenance": file_ref(PREVIOUS / "integrity.py"),
}
write("composition.json", composition)
print(json.dumps({"logicalFiles": len(logical), "snapshotBindings": len(bindings), "bindingKinds": dict(collections.Counter(x["reconstruction"]["kind"] for x in bindings)), "historicalRuns": len(history), "overlay": overlay}))
