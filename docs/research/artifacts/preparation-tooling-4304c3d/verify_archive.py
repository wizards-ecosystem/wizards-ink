import hashlib
import json
from pathlib import Path


root = Path(__file__).resolve().parent
manifest = json.loads((root / "archive.json").read_text(encoding="utf-8"))
expected = manifest["files"]
actual = {
    path.relative_to(root).as_posix()
    for path in root.rglob("*")
    if path.is_file() and path != root / "archive.json"
}
assert actual == set(expected), (actual - set(expected), set(expected) - actual)
for name, record in expected.items():
    file = root / name
    assert not file.is_symlink() and file.resolve().is_relative_to(root), name
    data = file.read_bytes()
    assert len(data) == record["bytes"], name
    assert hashlib.sha256(data).hexdigest() == record["sha256"], name
reviews = json.loads(
    (root / "review-source-verification.json").read_text(encoding="utf-8")
)
for record in reviews:
    data = (root / record["archivePath"]).read_bytes()
    assert hashlib.sha256(data).hexdigest() == record["sha256"], record["path"]
print(f"Verified {len(expected)} files and {len(reviews)} review source identities.")
