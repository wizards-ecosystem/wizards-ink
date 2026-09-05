from pathlib import Path
import gzip
import hashlib
import json

root = Path(__file__).resolve().parent
data = json.loads((root / "inventory.json").read_bytes())
entries = data["files"]
expected = {row["path"] for row in entries} | {"inventory.json"}
actual = {p.relative_to(root).as_posix() for p in root.rglob("*") if p.is_file()}
assert len(entries) == len(expected) - 1
assert expected == actual, (expected - actual, actual - expected)
decoded = {}
for row in entries:
    p = root / row["path"]
    assert p.resolve().is_relative_to(root)
    raw = p.read_bytes()
    assert len(raw) == row["bytes"]
    assert hashlib.sha256(raw).hexdigest() == row["sha256"]
    if "decodedPath" in row:
        raw = gzip.decompress(raw)
        assert len(raw) == row["decodedBytes"]
        assert hashlib.sha256(raw).hexdigest() == row["decodedSha256"]
        decoded[row["decodedPath"]] = raw
owner = json.loads((root / "owner-acceptance.json").read_bytes())
assert owner["ownerAnswer"] == "Accept the proposed contract"
assert owner["proposal"]["sha256"] == hashlib.sha256(decoded["README.md"]).hexdigest()
assert owner["proposal"]["packetSha256"] == hashlib.sha256(decoded["packet.json"]).hexdigest()
packet = json.loads(decoded["packet.json"])
for row in packet["files"]:
    raw = decoded[row["path"]]
    assert hashlib.sha256(raw).hexdigest() == row["sha256"]
print(f"Verified {len(entries)} retained files and {len(decoded)} original proposal files; no execution evidence asserted.")
