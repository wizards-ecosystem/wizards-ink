import gzip
import hashlib
import json
import re
from pathlib import Path

root = Path(__file__).resolve().parent


def read_json(name):
    return json.loads((root / name).read_text(encoding="utf-8"))


def digest(raw):
    return hashlib.sha256(raw).hexdigest()


archive = read_json("archive.json")
for name, entry in archive["files"].items():
    raw = (root / name).read_bytes()
    assert len(raw) == entry["bytes"], name
    assert digest(raw) == entry["sha256"], name
assert set(archive["files"]) == {
    path.relative_to(root).as_posix()
    for path in root.rglob("*")
    if path.is_file() and path != root / "archive.json"
}

payload = gzip.decompress((root / "queries.jsonl.gz").read_bytes())
assert len(payload) == archive["commonPayload"]["uncompressedBytes"]
assert digest(payload) == archive["commonPayload"]["uncompressedSha256"]
rows = [json.loads(line) for line in payload.splitlines()]
inputs = read_json("inputs.json")
population = read_json("population.json")
validation = read_json("validation.json")
assert [row["id"] for row in rows] == [case["id"] for case in inputs]
assert len(inputs) == validation["parity"]["cases"] == 953
for case in inputs:
    assert digest(case["source"].encode("utf-8")) == case["sourceSha256"]
    expected = population["committedSources"].get(case["id"], population["generatedSources"].get(case["id"]))
    assert case["sourceSha256"] == expected, case["id"]
assert len(population["committedSources"]) == 951
assert sum(bool(row["holes"]) for row in rows) == 24
assert sum(len(row["holes"]) for row in rows) == 29
cursors = [query for row in rows for query in row["queries"] if query["origin"] == "cursor"]
assert len(cursors) == 4
assert sum(query["fits"] is not None for query in cursors) == 3

source_map = read_json("source-map.json")
assert len(source_map["files"]) == 7
for name, entry in source_map["files"].items():
    assert digest((root / entry["copy"]).read_bytes()) == validation["sourceHashes"][name]
    assert entry["sha256"] == entry["gitBlobSha256"] == validation["sourceHashes"][name]
for command in validation["commands"]:
    assert command["exitCode"] == 0
    assert digest((root / command["log"]).read_bytes()) == command["sha256"]
summaries = re.findall(r"test result: \w+\. (\d+) passed; (\d+) failed; (\d+) ignored", (root / "test.log").read_text(encoding="utf-8"))
totals = dict(zip(("passed", "failed", "ignored"), (sum(int(row[index]) for row in summaries) for index in range(3))))
assert totals == validation["commands"][-1]["totals"] == {"passed": 1485, "failed": 0, "ignored": 3}
assert validation["sourceStableThroughGate"]
print(f"Verified {len(archive['files'])} retained files, 953 query cases, seven source copies, and 1,485 passing tests.")
