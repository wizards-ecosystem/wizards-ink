import gzip
import hashlib
import json
from pathlib import Path

source = Path(__file__).resolve().parent
output = Path.cwd() / "docs/research/artifacts/inference-patterns-056b71c"

def digest(raw):
    return hashlib.sha256(raw).hexdigest()

files = {}
for path in sorted(source.rglob("*")):
    if not path.is_file():
        continue
    assert path.suffix in {".py", ".rs", ".json", ".log", ".md", ".patch", ".wzi"}, path
    name = path.relative_to(source).as_posix()
    raw = path.read_bytes()
    sha = digest(raw)
    compressed = path.suffix == ".json" and len(raw) >= 32000
    storage = f"payload/shared/{sha}.json.gz" if compressed else "payload/" + name
    stored = gzip.compress(raw, compresslevel=9, mtime=0) if compressed else raw
    destination = output / storage
    destination.parent.mkdir(parents=True, exist_ok=True)
    if destination.exists():
        assert destination.read_bytes() == stored
    else:
        destination.write_bytes(stored)
    files[name] = {"storage": storage, "encoding": "gzip" if compressed else "identity", "sha256": sha, "bytes": len(raw), "storedSha256": digest(stored), "storedBytes": len(stored)}
manifest = {"schema": 1, "baseCommit": "4304c3d8e593e76b7ab1c9238d0c062f1ed5cba8", "implementationCommit": "056b71c70a6c3a9e16afa5b1300d569c4a00b884", "scope": "Bounded G-022 pattern ownership extraction and subsequent per-alternative name-set repair; phase 1 and final evidence separated; no publication, other-host or performance gate claim.", "files": files, "supportFiles": {name: {"sha256": digest((output / name).read_bytes()), "bytes": (output / name).stat().st_size} for name in (".gitattributes", "README.md", "verify.py")}}
(output / "archive.json").write_text(json.dumps(manifest, ensure_ascii=False, indent=2) + "\n", encoding="utf-8", newline="\n")
print(json.dumps({"retainedFiles": len(files), "storedBytes": sum(path.stat().st_size for path in output.rglob("*") if path.is_file()), "archiveJsonSha256": digest((output / "archive.json").read_bytes())}), flush=True)
