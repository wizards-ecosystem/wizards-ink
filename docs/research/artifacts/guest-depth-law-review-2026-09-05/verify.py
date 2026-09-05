"""Verify the portable law-review packet without executing retained helpers."""
import difflib
import gzip
import hashlib
import io
import json
from pathlib import Path, PurePosixPath
import re
import tarfile


def identity(raw):
    return {"bytes": len(raw), "sha256": hashlib.sha256(raw).hexdigest()}


def relative(name):
    value = PurePosixPath(name)
    assert name and not value.is_absolute() and ".." not in value.parts
    assert str(value) == name and ":" not in name and "\\" not in name
    return value


def same(raw, expected):
    assert identity(raw) == expected, (identity(raw), expected)
    return raw


def main():
    folder = Path(__file__).resolve().parent
    inventory = json.loads((folder / "archive.json").read_bytes())
    actual = set()
    for path in folder.rglob("*"):
        assert not path.is_symlink()
        if path.is_file() and path != folder / "archive.json":
            actual.add(path.relative_to(folder).as_posix())
    assert actual == set(inventory["files"])
    for name, expected in inventory["files"].items():
        same((folder / relative(name)).read_bytes(), expected)
    tar_raw = gzip.decompress((folder / "records.tar.gz").read_bytes())
    same(tar_raw, inventory["tar_raw"])
    logical = {}
    with tarfile.open(fileobj=io.BytesIO(tar_raw), mode="r:") as archive:
        for member in archive.getmembers():
            relative(member.name)
            assert member.isfile() and member.name not in logical
            assert member.name in inventory["members"]
            logical[member.name] = same(archive.extractfile(member).read(), inventory["members"][member.name])
    assert set(logical) == set(inventory["members"])
    for name, alias in inventory["aliases"].items():
        relative(name)
        assert name not in logical and alias["source"] in inventory["members"]
        raw = logical[alias["source"]]
        if alias["transform"] == "gzip-decode":
            raw = gzip.decompress(raw)
        else:
            assert alias["transform"] == "identity"
        logical[name] = same(raw, alias["raw"])
    assert set(logical) == set(inventory["origins"])
    for prefix, packet in inventory["packets"].items():
        same(logical[prefix + "/packet.json"], packet["raw"])
        owner = json.loads(logical[prefix + "/packet.json"])
        entries = owner["files"]
        if isinstance(entries, list):
            entries = {row["path"]: {key: row[key] for key in ("bytes", "sha256")} for row in entries}
        assert len(entries) == packet["payloads"]
        assert {name.removeprefix(prefix + "/") for name in logical if name.startswith(prefix + "/")} == set(entries) | {"packet.json"}
        for name, expected in entries.items():
            same(logical[prefix + "/" + name], expected)

    def read(name):
        return json.loads(logical[name])

    original = read("original/packet.json")
    independent = read("independent/packet.json")
    readback = read("independent/readback.json")
    sources = read("original/source-identity.json")
    source_map = {row["path"]: {key: row[key] for key in ("bytes", "sha256")} for row in sources["files"]}
    assert len(source_map) == original["sourceFiles"] == 33
    assert source_map == readback["sources_before"] == readback["sources_after"]
    assert sources["base"] == readback["base"] == original["base"] == inventory["base"]
    assert independent["base_frozen_packet_sha256"] == identity(logical["original/packet.json"])["sha256"]
    same(logical["original/packet.json"], {key: readback["packet"][key] for key in ("bytes", "sha256")})
    same(logical["original/reviewed.patch"], {key: readback["patch"][key] for key in ("bytes", "sha256")})
    assert original["patchSha256"] == readback["patch"]["sha256"]
    patch_paths = re.findall(rb"^diff --git a/(\S+) b/(\S+)$", logical["original/reviewed.patch"], re.MULTILINE)
    assert len(patch_paths) == 33 and all(a == b for a, b in patch_paths)
    assert {a.decode() for a, _ in patch_paths} == set(source_map)
    assert logical["original/inputs-before.json"] == logical["original/inputs-after.json"]
    inputs = read("original/inputs-before.json")
    assert len(inputs) == len({row["path"] for row in inputs}) == readback["input_count"] == 3284
    by_path = {row["path"]: {key: row[key] for key in ("bytes", "sha256")} for row in inputs}
    for name, expected in source_map.items():
        assert by_path[name] == expected
    summary = read("original/summary.json")
    assert summary["identity"] == read("original/identity.json")
    assert summary["allChecksPassed"] and summary["inputsStable"] and original["sourceStableAfterGate"]
    totals = [0, 0, 0]
    groups = 0
    for command in summary["checks"]:
        assert command["exitCode"] == 0
        raw = logical["original/" + command["log"]]
        assert identity(raw)["sha256"] == command["logSha256"]
        rows = re.findall(rb"test result: (?:ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored;", raw)
        assert len(rows) == len(command["testSummaries"])
        for row, recorded in zip(rows, command["testSummaries"]):
            assert tuple(map(int, row)) == tuple(recorded[key] for key in ("passed", "failed", "ignored"))
            totals = [left + int(right) for left, right in zip(totals, row)]
        groups += len(rows)
    assert totals == [18, 0, 0] and groups == 5
    assert readback["recount"] == {"passed": 18, "failed": 0, "ignored": 0, "groups": 5}
    for name, expected in inventory["fixed_source_references"].items():
        assert source_map[name] == expected
    authority_name = "docs/research/artifacts/guest-depth-contract-2026-09-05/owner-acceptance.json"
    assert source_map[authority_name] == {key: readback["authority"][key] for key in ("bytes", "sha256")}

    draft = read("independent/followup/draft.json")
    review = read("independent/followup/review.json")
    assert draft["base_frozen_patch_sha256"] == original["patchSha256"]
    assert len(draft["changes"]) == 5
    regenerated = b""
    for name, change in sorted(draft["changes"].items()):
        before = same(logical["independent/followup/before/" + name], change["before"])
        after = same(logical["independent/followup/after/" + name], change["after"])
        assert change["before"] == source_map[name]
        regenerated += f"diff --git a/{name} b/{name}\n".encode()
        regenerated += b"".join(difflib.diff_bytes(difflib.unified_diff, before.splitlines(True), after.splitlines(True),
                                                  fromfile=("a/" + name).encode(), tofile=("b/" + name).encode()))
    assert regenerated == logical["independent/followup/proposed.patch"]
    same(regenerated, draft["patch"])
    assert review["patch"] == draft["patch"] and review["apply_check"]["exit_code"] == 0
    same(logical["independent/followup/apply-check.log"], review["apply_check"]["log"])
    assert review["original_33_sources_unchanged"] and review["remaining_findings"] == []
    assert len(readback["pending_case_ids"]) == len(set(readback["pending_case_ids"])) == draft["original_pending_case_count"] == 14
    assert draft["new_case_count"] == 0 and set(draft["refined_case_ids"]) <= set(readback["pending_case_ids"])
    print(json.dumps({"status": "pass", "logicalFiles": len(logical), "storedMembers": len(inventory["members"]),
                      "aliases": len(inventory["aliases"]), "originalSourceIdentities": 33, "inputMapEntries": 3284,
                      "recordedDocumentationTests": {"passed": 18, "failed": 0, "ignored": 0, "groups": 5},
                      "followupBeforeAfterPairs": 5, "runtimeAcceptanceExecutedByVerifier": False}, indent=2))


if __name__ == "__main__":
    main()
