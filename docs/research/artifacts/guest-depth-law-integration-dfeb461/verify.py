"""Verify retained law-integration evidence without running original helpers."""
import argparse
import copy
import gzip
import hashlib
import io
import json
from pathlib import Path, PurePosixPath, PureWindowsPath
import re
import subprocess
import tarfile


def identity(raw):
    return {"bytes": len(raw), "sha256": hashlib.sha256(raw).hexdigest()}


def relative(name):
    path = PurePosixPath(name)
    assert name and not path.is_absolute() and ".." not in path.parts
    assert str(path) == name and ":" not in name and "\\" not in name
    return path


def same(raw, expected):
    assert identity(raw) == expected, (identity(raw), expected)
    return raw


def load(folder):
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
    records = {}
    with tarfile.open(fileobj=io.BytesIO(tar_raw), mode="r:") as archive:
        for member in archive.getmembers():
            relative(member.name)
            assert member.isfile() and member.name not in records
            assert member.name in inventory["members"]
            records[member.name] = same(archive.extractfile(member).read(), inventory["members"][member.name])
    assert set(records) == set(inventory["members"])
    for name, alias in inventory["aliases"].items():
        relative(name)
        assert name not in records and alias["source"] in inventory["members"]
        assert alias["transform"] == "identity"
        records[name] = same(records[alias["source"]], alias["raw"])
    assert set(records) == set(inventory["origins"])
    return inventory, records


def checks(inventory, records):
    def read(name):
        return json.loads(records["combined/" + name])

    composition = read("source-composition.json")
    gate = read("full-gate/gate.json")
    site = read("site/readback.json")
    assert composition["base"] == gate["base"] == inventory["base"]
    assert len(composition["bindings"]) == len({row["path"] for row in composition["bindings"]}) == 33
    assert sum(row["followupApplied"] for row in composition["bindings"]) == 5
    assert composition["originalPatch"] == inventory["law_patches"]["original"]
    assert composition["followupPatch"] == inventory["law_patches"]["followup"]
    before = records["combined/full-gate/inputs-before.json"]
    assert before == records["combined/full-gate/inputs-after.json"] == records["combined/site/inputs.json"]
    inputs = json.loads(before)
    by_path = {row["file"]: row["sha256"] for row in inputs}
    assert len(inputs) == len(by_path) == gate["inputCount"] == site["inputPaths"] == 2572
    assert identity(before)["sha256"] == gate["inputsMapSha256"] == site["inputsMapSha256"]
    assert gate["inputsStable"] and site["inputsStable"] and composition["compilerInputsUnchanged"]
    compiler = [row for row in inputs if row["file"] in {"Cargo.toml", "Cargo.lock", "rust-toolchain", "rust-toolchain.toml", "build.rs"}
                or row["file"].startswith(".cargo/") or row["file"].startswith("crates/") and "target" not in PurePosixPath(row["file"]).parts]
    assert len(compiler) == gate["compilerInputCount"] == composition["compilerInputCount"] == 1555
    digest = hashlib.sha256()
    for row in sorted(compiler, key=lambda row: PureWindowsPath(row["file"])):
        digest.update(json.dumps(row, sort_keys=True).encode())
    assert digest.hexdigest() == gate["compilerInputsSha256"] == composition["compilerInputsSha256"]
    assert [row["name"] for row in gate["commands"]] == ["fmt", "clippy", "tests"]
    for command in gate["commands"]:
        assert command["exit"] == 0 and command["inputsStable"]
        assert identity(records["combined/full-gate/" + command["name"] + ".log"])["sha256"] == command["logSha256"]
    test_rows = re.findall(rb"^test result: (?:ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored;", records["combined/full-gate/tests.log"], re.MULTILINE)
    counts = dict(zip(("passed", "failed", "ignored"), (sum(int(row[i]) for row in test_rows) for i in range(3))))
    assert counts == gate["tests"] == {"passed": 1526, "failed": 0, "ignored": 3}
    assert len(test_rows) == gate["groups"] == 67 and "finishedUtc" in gate
    log = records["combined/site/build.log"]
    assert site["exit"] == 0 and site["environment"]["SITE_PUBLIC"] == "0" and site["nodeVersion"] == "v24.20.0"
    assert identity(log)["sha256"] == site["logSha256"]
    for label, expected in (("tests", 40), ("pass", 40), ("fail", 0)):
        assert re.findall(rf"(?m)^.*?\b{label} (\d+)\s*$", log.decode()) == [str(expected)]
    assert re.findall(rb"staged (\d+) canonical documents", log) == [b"231"]
    assert re.findall(rb"checked (\d+) HTML pages and (\d+) static files", log) == [(b"256", b"759")]
    delta = read("reconciliation/readback.json")
    assert delta["base"] == composition["base"] and delta["exit"] == 0 and delta["compilerIdentityUnchanged"]
    assert identity(records["combined/reconciliation/build.log"])["sha256"] == delta["logSha256"]
    assert delta["beforeGitPath"] == inventory["manifest_base"]["path"] and delta["beforeSha256"] == inventory["manifest_base"]["sha256"]
    assert by_path[delta["beforeGitPath"]] == delta["afterSha256"]
    assert delta["observationsUnchanged"] == 642
    assert [row["path"] for row in delta["changes"]] == [["review_artifacts", 11, "law_sources", 8, "current_sha256"], ["review_artifacts", 11, "law_sources", 9, "current_sha256"]]
    binding_map = {row["path"]: row for row in composition["bindings"]}
    for change, name in zip(delta["changes"], ("STATUS.md", "ROADMAP.md")):
        assert change["before"] == binding_map[name]["rootBefore"]["sha256"]
        assert change["after"] == binding_map[name]["after"]["sha256"] == by_path[name]
    later = {row["path"]: {"import": row["after"]["sha256"], "gate": by_path[row["path"]]}
             for row in composition["bindings"] if row["path"] in by_path and row["after"]["sha256"] != by_path[row["path"]]}
    assert later == inventory["later_authored_context"]
    owner = json.loads(records["independent/packet.json"])
    entries = owner["files"]
    if isinstance(entries, list):
        entries = {row["path"]: {key: row[key] for key in ("bytes", "sha256")} for row in entries}
    assert {name.removeprefix("independent/") for name in records if name.startswith("independent/")} == set(entries) | {"packet.json"}
    for name, expected in entries.items():
        same(records["independent/" + name], expected)
    same(records["independent/packet.json"], inventory["independent_packet"])
    review = json.loads(records["independent/readback.json"])
    assert review["root_base"] == composition["base"]
    same(records["combined/source-composition.json"], review["composition_record"])
    assert review["original_patch"] == composition["originalPatch"] and review["followup_patch"] == composition["followupPatch"]
    assert review["compiler"]["count"] == 1555 and review["compiler"]["aggregate"] == digest.hexdigest()
    assert set(review["corrected_paths"]) == {row["path"] for row in composition["bindings"] if row["followupApplied"]}
    assert len(review["original_33_reconstructed_from_git_and_patch"]) == 33
    for row in review["original_33_reconstructed_from_git_and_patch"]:
        binding = binding_map[row["path"]]
        assert row["root_before"] == binding["rootBefore"]
        assert row["original_postimage"] == binding["originalPostimage"]
        assert row["composed_law_postimage"] == binding["after"]
        if row["path"] in by_path:
            assert row["current"]["sha256"] == by_path[row["path"]]
        assert row["context_only_delta"] == (row["path"] in later)
    reconciliation = review["manifest_reconciliation"]
    assert reconciliation["before"]["sha256"] == delta["beforeSha256"] and reconciliation["after"]["sha256"] == delta["afterSha256"]
    assert reconciliation["derived_law_hash_changes"] == delta["changes"]
    assert reconciliation["historical_observations_unchanged"] == 642 and reconciliation["all_other_json_unchanged"]
    return {"rustTests": counts, "rustGroups": 67, "inputMapEntries": 2572,
            "compilerInputs": 1555, "protectedSite": {"tests": 40, "staged": 231, "html": 256, "static": 759},
            "recordedPreservedObservations": 642, "derivedManifestFieldChanges": 2}


def repository_checks(repository, inventory, records):
    for reference in inventory["fixed_references"].values():
        same((repository / relative(reference["path"])).read_bytes(), reference["raw"])
    reference = inventory["manifest_base"]
    relative(reference["path"])
    raw = subprocess.check_output(["git", "cat-file", "blob", inventory["base"] + ":" + reference["path"]], cwd=repository)
    assert identity(raw)["sha256"] == reference["sha256"]
    before = json.loads(raw)
    after = copy.deepcopy(before)
    delta = json.loads(records["combined/reconciliation/readback.json"])
    assert (json.dumps(before, indent=2, ensure_ascii=False) + "\n").encode().replace(b"\n", b"\r\n") == raw
    for change in delta["changes"]:
        target = after
        for part in change["path"][:-1]:
            target = target[part]
        assert target[change["path"][-1]] == change["before"]
        target[change["path"][-1]] = change["after"]
    serialized = (json.dumps(after, indent=2, ensure_ascii=False) + "\n").encode().replace(b"\n", b"\r\n")
    assert identity(serialized)["sha256"] == delta["afterSha256"]
    assert before["problems"] == after["problems"]
    assert sum(len(row["verification"]["observations"]) for row in after["problems"]) == 642
    assert after["compiler_inputs_sha256"] == json.loads(records["combined/source-composition.json"])["compilerInputsSha256"]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repository", type=Path, help="Additionally read fixed archive references and reconstruct the manifest delta from its named Git blob.")
    args = parser.parse_args()
    inventory, records = load(Path(__file__).resolve().parent)
    summary = checks(inventory, records)
    if args.repository is not None:
        repository_checks(args.repository.resolve(), inventory, records)
        summary["repositoryManifestReconstruction"] = "pass"
    else:
        summary["repositoryChecks"] = "not requested; fixed external bytes and base Git manifest were not read"
    print(json.dumps({"status": "pass", "logicalRecords": len(records), **summary}, indent=2))


if __name__ == "__main__":
    main()
