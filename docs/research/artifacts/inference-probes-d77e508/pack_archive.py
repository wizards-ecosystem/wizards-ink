import gzip
import hashlib
import json
import shutil
import subprocess
from pathlib import Path


root = Path.cwd()
evidence = root / "target/probe-owner"
readbacks = root.parent / "wizards-ink/target/preparation-checkpoint-0bdc012"
source_commit = "d77e508ef8f2fbda79ffa7e744e349696a9b6c5c"
base_commit = "4304c3d8e593e76b7ab1c9238d0c062f1ed5cba8"
archive = root / "docs/research/artifacts/inference-probes-d77e508"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def sha(raw):
    return hashlib.sha256(raw).hexdigest()


def git(*args):
    return subprocess.check_output(["git", *args], cwd=root)


def write_json(path, value):
    path.write_text(json.dumps(value, indent=2) + "\n", encoding="utf-8", newline="\n")


require(git("rev-parse", "HEAD").decode().strip() == source_commit, "unexpected HEAD")
require(git("rev-parse", "HEAD^").decode().strip() == base_commit, "unexpected parent")
require(not (archive / "archive.json").exists(), "archive already inventoried")
require({path.name for path in archive.iterdir()} == {"README.md", "verify_archive.py"}, "archive scaffold differs")
frozen_manifest = json.loads((evidence / "artifact-hashes-canonical.json").read_bytes())
expected = set(frozen_manifest) | {"artifact-hashes-canonical.json"}
require({path.relative_to(evidence).as_posix() for path in evidence.rglob("*") if path.is_file()} == expected, "frozen evidence membership differs")
for name, record in frozen_manifest.items():
    raw = (evidence / name).read_bytes()
    require(sha(raw) == record["sha256"] and len(raw) == record["bytes"], f"frozen evidence differs: {name}")

packed = {}
for name in sorted(expected):
    source = evidence / name
    raw = source.read_bytes()
    original_name = "evidence/" + name
    compressed = len(raw) >= 65536 and source.suffix in {".json", ".log"}
    stored_name = original_name + ".gz" if compressed else original_name
    target = archive / stored_name
    target.parent.mkdir(parents=True, exist_ok=True)
    stored = gzip.compress(raw, compresslevel=9, mtime=0) if compressed else raw
    target.write_bytes(stored)
    packed[stored_name] = {"sha256": sha(stored), "bytes": len(stored), "encoding": "gzip" if compressed else "identity", "originalPath": original_name, "originalSha256": sha(raw), "originalBytes": len(raw)}

(archive / "reviews").mkdir()
for name in ["probe-owner-readback.json", "probe-canonical-readback.json"]:
    shutil.copyfile(readbacks / name, archive / "reviews" / name)
shutil.copyfile(root / "target/probe-staged-verification.json", archive / "staged-verification.json")
shutil.copyfile(Path(__file__), archive / "pack_archive.py")
source_map = json.loads((evidence / "source-hashes.json").read_bytes())
require(set(git("diff", "--name-only", base_commit, source_commit).decode().splitlines()) == set(source_map), "commit paths differ")
files = {}
for path, expected_source in source_map.items():
    if expected_source["deleted"]:
        require(not git("ls-tree", "--name-only", source_commit, "--", path), f"deletion differs: {path}")
        files[path] = {"deleted": True}
    else:
        raw = git("show", source_commit + ":" + path)
        require(raw == (evidence / "source" / path).read_bytes() and sha(raw) == expected_source["sha256"], f"commit source differs: {path}")
        files[path] = {"deleted": False, "sha256": sha(raw), "bytes": len(raw), "gitBlob": git("rev-parse", source_commit + ":" + path).decode().strip()}
record = {"schemaVersion": 1, "sourceCommit": source_commit, "baseCommit": base_commit, "sourceTree": git("rev-parse", source_commit + "^{tree}").decode().strip(), "branchAtCommit": "codex/g022-probes", "exactReviewedPaths": len(files), "committedBytesMatchFrozenSourceCopies": True, "preCommitGate": "Original fmt, all-target Clippy with denied warnings, and full Rust test logs apply to these unchanged source bytes. Archive preparation occurs after the gate and source commit.", "files": files}
write_json(archive / "commit-record.json", record)
(archive / "committed.patch").write_bytes(git("diff", "--binary", base_commit, source_commit, "--", *source_map))
write_json(archive / "packaging.json", {"schemaVersion": 1, "command": ["py", "target/pack_probe_archive.py"], "cwd": str(root), "frozenEvidenceDirectory": str(evidence), "rootReadbacksDirectory": str(readbacks), "frozenEvidenceFiles": len(packed), "frozenEvidenceRawBytes": sum(entry["originalBytes"] for entry in packed.values()), "compressedFiles": sum(entry["encoding"] == "gzip" for entry in packed.values()), "compression": "gzip level9 mtime0 for JSON/log payloads of at least65536 bytes; all original bytes recoverable", "existingEvidenceModified": False, "sourceCommit": source_commit})
for path in sorted(archive.rglob("*")):
    if path.is_file():
        name = path.relative_to(archive).as_posix()
        if name not in packed:
            raw = path.read_bytes()
            packed[name] = {"sha256": sha(raw), "bytes": len(raw), "encoding": "identity", "originalPath": name, "originalSha256": sha(raw), "originalBytes": len(raw)}
manifest = {"schemaVersion": 1, "sourceCommit": source_commit, "baseCommit": base_commit, "storedFiles": len(packed), "manifestExclusion": "Only this root archive.json is excluded to avoid self-reference; all other files are inventoried.", "files": dict(sorted(packed.items()))}
write_json(archive / "archive.json", manifest)
print(json.dumps({"archive": str(archive), "storedFiles": len(packed), "storedBytes": sum(entry["bytes"] for entry in packed.values()), "restoredBytes": sum(entry["originalBytes"] for entry in packed.values()), "archiveManifestSha256": sha((archive / "archive.json").read_bytes())}, indent=2))
