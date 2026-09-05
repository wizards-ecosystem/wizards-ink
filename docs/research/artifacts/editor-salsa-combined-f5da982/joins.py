"""Finite joins over retained records; no original harness or capture is imported."""
import copy
import hashlib
import json
import re


def sha(raw):
    return hashlib.sha256(raw).hexdigest()


def counts(raw):
    rows = re.findall(rb"test result: (?:ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored;", raw)
    assert rows
    return dict(zip(("passed", "failed", "ignored"), (sum(int(row[i]) for row in rows) for i in range(3)))), len(rows)


def input_map(value, count):
    assert len(value["files"]) == len({row["file"] for row in value["files"]}) == count
    digest = hashlib.sha256()
    for row in value["files"]:
        assert set(row) == {"file", "sha256"}
        digest.update(json.dumps(row, sort_keys=True).encode())
    assert digest.hexdigest() == value["sha256"]


def verify_records(records, inventory):
    def read(name):
        return json.loads(records["combined/" + name])

    composition = read("source-composition.json")
    assert composition["base"] == inventory["base"]
    input_map(composition["compilerInputsBefore"], 1551)
    input_map(composition["compilerInputs"], 1555)
    rows = composition["bindings"]
    assert len(rows) == len({row["path"] for row in rows}) == 16
    assert sum(row["owner"] == "salsa" for row in rows) == 10
    assert sum(row["owner"] == "atomic" for row in rows) == 6
    before = {row["file"]: row["sha256"] for row in composition["compilerInputsBefore"]["files"]}
    after = {row["file"]: row["sha256"] for row in composition["compilerInputs"]["files"]}
    changed = {name for name in before.keys() | after.keys() if before.get(name) != after.get(name)}
    assert changed == {row["path"] for row in rows}
    for row in rows:
        assert before.get(row["path"]) == (row["before"]["sha256"] if row["before"] else None)
        assert after[row["path"]] == row["after"]["sha256"]
    first = records["combined/full-gate/compiler-inputs-before.json"]
    assert first == records["combined/full-gate/compiler-inputs-after.json"]
    assert first == records["combined/reviewed82/compiler-inputs.json"]
    assert json.loads(first) == composition["compilerInputs"]
    gate = read("full-gate/gate.json")
    assert gate["base"] == composition["base"] and gate["compilerInputsStable"]
    assert gate["compilerInputsSha256"] == composition["compilerInputs"]["sha256"]
    assert gate["compilerInputCount"] == 1555
    assert [c["name"] for c in gate["commands"]] == ["fmt", "clippy", "tests", "stack-profile-clippy", "protocol", "msrv-default", "msrv-stack-profile"]
    for command in gate["commands"]:
        assert command["exit"] == 0 and command["compilerInputsCheckedBeforeAndAfter"]
        assert sha(records[f'combined/full-gate/{command["name"]}.log']) == command["logSha256"]
    rust_counts, groups = counts(records["combined/full-gate/tests.log"])
    assert rust_counts == gate["tests"] == {"passed": 1526, "failed": 0, "ignored": 3}
    assert groups == gate["testGroups"] == 67
    assert counts(records["combined/full-gate/protocol.log"])[0] == {"passed": 1, "failed": 0, "ignored": 0}
    commands = read("reviewed82/commands.json")
    assert commands["compilerInputsStable"] and commands["compilerInputsSha256"] == gate["compilerInputsSha256"]
    assert commands["base"] == composition["base"]
    assert commands["runSha256"] == inventory["references"]["run"]["raw"]["sha256"]
    for command in commands["commands"]:
        assert command["exit"] == 0
        assert sha(records["combined/reviewed82/" + command["log"]]) == command["logSha256"]
    cases = read("reviewed82/inputs-before.json")
    assert len(cases["sources"]) == 82 and len(cases["reviews"]) == 23
    assert sum(row["test_blocks"] for row in cases["sources"].values()) == cases["test_blocks_per_backend"] == 390
    assert cases["timeout_seconds_per_process"] == 120 and cases["reuse"] is False
    docs = read("final-docs/law.json")
    assert docs["exit"] == 0 and docs["documentationInputsStable"]
    assert len(read("final-docs/inputs.json")) == docs["documentationInputCount"] == 236
    assert sha(records["combined/final-docs/law.log"]) == docs["logSha256"]
    assert counts(records["combined/final-docs/law.log"]) == ({"passed": 13, "failed": 0, "ignored": 0}, 4)
    assert docs["tests"] == {"passed": 13, "failed": 0, "ignored": 0} and docs["groups"] == 4
    site = read("final-site/readback.json")
    assert site["exit"] == 0 and site["inputsStable"] and site["environment"]["SITE_PUBLIC"] == "0"
    assert len(read("final-site/inputs.json")) == site["inputPaths"] == 2570
    assert sha(records["combined/final-site/inputs.json"]) == site["inputsMapSha256"]
    log = records["combined/final-site/build.log"]
    assert sha(log) == site["logSha256"]
    assert re.findall(rb"staged (\d+) canonical documents", log) == [b"229"]
    assert re.findall(rb"checked (\d+) HTML pages and (\d+) static files", log) == [(b"254", b"754")]
    for label, expected in (("tests", 40), ("pass", 40), ("fail", 0)):
        assert re.findall(rf"(?m)^.*?\b{label} (\d+)\s*$", log.decode()) == [str(expected)]
    hosted = read("hosted-readback/readback.json")
    assert hosted["source"] == composition["base"]
    assert sum(run["jobs"] for run in hosted["runs"]) == 14
    for name, expected in hosted["files"].items():
        raw = records["combined/hosted-readback/" + name]
        assert len(raw) == expected["bytes"] and sha(raw) == expected["sha256"]
    for run in hosted["runs"]:
        prefix = "hosted-readback/" + run["kind"]
        jobs = read(prefix + "-jobs.json")["jobs"]
        assert len(jobs) == run["jobs"] and sum(len(job["steps"]) for job in jobs) == run["executedSteps"] == 0
        assert read(prefix + "-run.json")["head_sha"] == composition["base"]
        annotations = read(prefix + "-annotations.json")
        assert [row["message"] for row in annotations] == run["annotations"]
        assert all("spending limit" in row["message"] for row in annotations)
    owner = json.loads(records["independent/packet.json"])
    actual = {name.removeprefix("independent/") for name in records if name.startswith("independent/") and name != "independent/packet.json"}
    assert actual == {row["path"] for row in owner["files"]}
    for row in owner["files"]:
        raw = records["independent/" + row["path"]]
        assert len(raw) == row["bytes"] and sha(raw) == row["sha256"]
    independent = json.loads(records["independent/audit-independent-readback.json"])
    assert independent["status"] == "pass"
    assert independent["compiler"]["sha256"] == gate["compilerInputsSha256"]
    assert independent["run"]["sha256"] == commands["runSha256"]
    assert independent["compiler"]["binarySha256"] == commands["binarySha256"]
    for field, name in (("inputs", "audit-independent-inputs.json"), ("script", "audit-independent-readback.py")):
        raw = records["independent/" + name]
        assert len(raw) == independent[field]["bytes"] and sha(raw) == independent[field]["sha256"]
    assert read("component-archive-readback.json")["archiveInventorySha256"] == inventory["references"]["components"]["raw"]["sha256"]
    return {"rustTests": rust_counts, "rustGroups": groups, "documentationTests": 13,
            "protectedSite": {"tests": 40, "html": 254, "static": 754, "staged": 229},
            "hostedJobsWithoutSteps": 14}


def successful(process):
    assert process["exit"] == 0 and not process["timeout"] and not process["error"] and not process["panic"]


def verify_portfolio(records, inventory, external, repository, git_blobs):
    run = json.loads(external["run"])
    manifest = json.loads(external["manifest"])
    prior = json.loads(records["combined/reviewed82/previous-manifest.json"])
    composition = json.loads(records["combined/source-composition.json"])
    inputs = json.loads(records["combined/reviewed82/inputs-before.json"])
    independent = json.loads(records["independent/audit-independent-inputs.json"])
    git_refs = independent["git_references"] + independent["dated_law_inputs"]
    assert all(row["git"] == composition["base"] for row in git_refs)
    source = git_blobs(repository, composition["base"], [row["path"] for row in git_refs])
    for row in git_refs:
        assert sha(source[row["path"]]) == row["sha256"] and len(source[row["path"]]) == row["bytes"]
    assert run["complete"] and run["binary_stable"] and run["compiler_inputs_stable"]
    assert run["timeout"] == 120 and len(run["selection"]) == len(set(run["selection"])) == len(run["records"]) == 82
    provenance = run["provenance"]
    assert provenance["source_binding"] == "built-from-recorded-inputs"
    assert provenance["compiler_inputs"] == composition["compilerInputs"]
    commands = json.loads(records["combined/reviewed82/commands.json"])
    assert provenance["binary"]["sha256"] == commands["binarySha256"]
    successful(provenance["build"])
    successful(provenance["binary"]["version"])
    build_rows = [json.loads(line) for line in provenance["build"]["stdout"].splitlines() if line]
    executables = [row["executable"] for row in build_rows if row.get("reason") == "compiler-artifact" and row.get("target", {}).get("name") == "wzi" and row.get("executable")]
    assert executables == [provenance["binary"]["path"]]
    input_map(run["harness"], len(run["harness"]["files"]))
    for row in run["harness"]["files"]:
        assert sha(source[row["file"]]) == row["sha256"]
    for name, expected in inputs["reviews"].items():
        assert sha(source[name]) == expected
    assert manifest["catalog_sha256"] == inputs["catalog"]["sha256"]
    total = 0
    by_file = {row["file"]: row for row in manifest["problems"]}
    assert len(by_file) == 150 and sum(row["present"] for row in by_file.values()) == 82
    assert {"problems/" + row["file"] for row in run["records"]} == set(run["selection"])
    for case in run["records"]:
        name = "evals/leetcode/problems/" + case["file"]
        assert sha(source[name]) == case["source_sha256"] == inputs["sources"][name]["sha256"]
        assert case["source_stable"] and case["outcome"] == "pass" and not case.get("reused", False)
        assert not case["any_timeout"] and not case["any_panic"] and not case["divergence"]
        assert set(case["steps"]) == {"fmt", "check", "test_vm", "test_tw"}
        for step in case["steps"].values():
            successful(step)
            assert step["command"][0] == provenance["binary"]["path"]
        assert json.loads(case["steps"]["check"]["stdout"]) == case["steps"]["check"]["parsed"] == []
        vm = json.loads(case["steps"]["test_vm"]["stdout"])
        tw = json.loads(case["steps"]["test_tw"]["stdout"])
        assert vm == tw == case["steps"]["test_vm"]["parsed"] == case["steps"]["test_tw"]["parsed"]
        assert len(vm) == case["test_count"] == inputs["sources"][name]["test_blocks"]
        assert all(row["passed"] and row["report"] is None for row in vm)
        titles = re.findall(r'^test "((?:[^"\\]|\\.)*)"\s*\{', source[name].decode(), re.MULTILINE)
        assert all("\\" not in title for title in titles)
        titles = [title.replace("{{", "{").replace("}}", "}") for title in titles]
        assert [row["test"] for row in vm] == titles
        current = by_file[case["file"]]
        assert current["implementation_review"]["status"] == "current-source-reviewed"
        assert current["verification"]["status"] == "pass" and current["verification"]["timeout_seconds"] == 120
        added = [row for row in current["verification"]["observations"] if row["run_sha256"] == sha(external["run"])]
        assert len(added) == 1 and added[0]["current_compiler"] and added[0]["artifact_status"] == "matching"
        assert added[0]["record"] == {key: case[key] for key in ("dir", "file", "source_sha256", "source_stable", "outcome", "test_count")}
        assert added[0]["binary_sha256"] == provenance["binary"]["sha256"]
        assert added[0]["compiler_inputs_sha256"] == composition["compilerInputs"]["sha256"]
        total += len(vm)
    assert total == 390
    preserved = 0
    for old in prior["problems"]:
        current = by_file[old["file"]]
        earlier = old["verification"]["observations"]
        actual = current["verification"]["observations"][:len(earlier)]
        expected = copy.deepcopy(earlier)
        for row in expected:
            row["current_compiler"] = False
        assert actual == expected
        preserved += len(earlier)
    assert preserved == 560 and sum(len(row["verification"]["observations"]) for row in manifest["problems"]) == 642
    refresh = json.loads(records["combined/final-reconciliation/readback.json"])
    assert refresh["exit"] == 0 and sha(external["manifest"]) == refresh["beforeSha256"]
    assert len(refresh["changes"]) == 1
    change = refresh["changes"][0]
    assert change["path"] == ".review_artifacts[11].law_sources[8].current_sha256"
    serialized_before = (json.dumps(manifest, indent=2, ensure_ascii=False) + "\n").encode().replace(b"\n", b"\r\n")
    assert serialized_before == external["manifest"]
    value = manifest["review_artifacts"][11]["law_sources"][8]
    assert value["current_sha256"] == change["before"]
    value["current_sha256"] = change["after"]
    serialized_after = (json.dumps(manifest, indent=2, ensure_ascii=False) + "\n").encode().replace(b"\n", b"\r\n")
    assert sha(serialized_after) == refresh["afterSha256"]
