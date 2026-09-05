import argparse
import collections
import gzip
import json
from pathlib import Path
import re

from integrity import aggregate, apply_hunks, git_blobs, identity, local, patch_files, read_json, require, sha


def component_entry(owner, inventory, name):
    row = inventory["files"][name]
    if owner == "core":
        return row["storage"], row["encoding"], row["bytes"], row["sha256"], row["storedBytes"], row["storedSha256"]
    if owner == "scalar":
        return name, row["encoding"], row["rawBytes"], row["rawSha256"], row["bytes"], row["sha256"]
    return name, row["encoding"], row["decodedBytes"], row["decodedSha256"], row["bytes"], row["sha256"]


def component_bytes(repository, component, inventory, owner, name):
    storage, encoding, size, digest, stored_size, stored_digest = component_entry(owner, inventory, name)
    directory = local(repository, component["path"]).parent
    stored = local(directory, storage).read_bytes()
    identity(stored, stored_size, stored_digest, storage)
    require(encoding in ("gzip", "identity"), "unknown component encoding")
    data = gzip.decompress(stored) if encoding == "gzip" else stored
    identity(data, size, digest, name)
    return data


def verify_component_review(raw, composition, components):
    review = read_json(raw["packet/component-archive-readback.json"])
    owners = {"core-oracle-493b199": "core", "bytecode-validator-493b199": "validator"}
    require(len(review["archives"]) == 2 and {row["archive"] for row in review["archives"]} == set(owners), "component review population differs")
    for row in review["archives"]:
        owner = owners[row["archive"]]
        component = components[owner]
        require(row["archiveSha256"] == composition["components"][owner]["sha256"] and row["verifierPassed"] is True, "component review identity/result differs")
        originals = row["originalTargetFilesByteEqual"]
        require(len(originals) == (28 if owner == "core" else 30), "component original readback count differs")
        names = {item["file"] for item in originals}
        require(len(names) == len(originals), "duplicate component original readback")
        missing = row["logicalFilesWithoutOriginalTargetCopy"]
        expected_missing = {"focused-01/source/" + name for name in (
            "crates/wizc/tests/core_oracle.rs", "crates/wizc/tests/core_reference/mod.rs",
            "crates/wizc/tests/fixtures/embedded/templates/core_oracle/program-01.wzi", "docs/formal/core-index.md",
        )} if owner == "core" else set()
        require(set(missing) == expected_missing and len(missing) == len(expected_missing), "reconstructed source distinction differs")
        logical = set(component["files"] if owner == "core" else component["logicalFiles"])
        require(names.isdisjoint(missing) and names | set(missing) == logical, "component original inventory differs")
        for item in originals:
            name = item["file"] if owner == "core" else component["logicalFiles"][item["file"]]
            _, _, size, digest, _, _ = component_entry(owner, component, name)
            require((item["bytes"], item["sha256"]) == (size, digest), "component original identity differs")


def verify_audit_review(raw, composition, compiler, base):
    review = read_json(raw["packet/audit-independent-readback.json"])
    require(review["schema"] == 1 and review["kind"] == "independent-reviewed82-evidence-readback" and review["status"] == "pass", "independent audit review differs")
    require(review["compiler"]["base"] == base and review["compiler"]["sha256"] == compiler["sha256"] and review["compiler"]["input_paths"] == 1548, "independent audit compiler differs")
    script = review["readback"]["verification_script"]
    identity(raw["packet/audit-independent-readback.py"], script["bytes"], script["sha256"], "independent assertion script")
    require(review["readback"]["guest_or_compiler_execution"] is False and review["readback"]["build_or_reconciliation_rerun"] is False, "independent readback execution boundary differs")
    for name in ("compiler-inputs.json", "gate.json"):
        record = review["artifacts"]["target/g023-combined-493b199/full-gate/" + name]
        identity(raw["packet/full-gate/" + name], record["bytes"], record["sha256"], name)
    linked = {row["path"]: row for row in composition["references"]}
    for name, record in review["artifacts"].items():
        if name in linked:
            require((record["bytes"], record["sha256"]) == (linked[name]["bytes"], linked[name]["sha256"]), "independent audit artifact binding differs")
    selection = review["selection"]
    require([selection[key] for key in ("catalog", "present", "missing", "sources_identical_to_pre_run", "review_files_unchanged", "current_source_reviewed_files")] == [150, 82, 68, 82, 23, 82], "independent selection counts differ")
    observations = review["observations"]
    require([observations[key] for key in ("files_passed", "case_processes", "test_blocks_per_backend", "process_timeout_seconds", "reused", "timeouts", "internal_panics", "divergences")] == [82, 328, 390, 120, 0, 0, 0, 0], "independent observation counts differ")
    reconciliation = review["reconciliation"]
    require([reconciliation[key] for key in ("historical_observations_preserved", "new_observations", "total_observations", "current_pass", "not_run")] == [396, 82, 478, 82, 68], "independent reconciliation counts differ")
    require(all(row["still_stale"] for row in reconciliation["derived_scope_context_hash_refreshes"]), "original scope review was promoted")
    return review


def verify_audit(references, compiler, base, independent):
    def named(suffix):
        return next(data for name, data in references.items() if name.endswith(suffix))

    run_data = named("oracles-combined-reviewed82-2026-09-05.json")
    run = read_json(run_data)
    readback = read_json(named("oracles-combined-readback-2026-09-05.json"))
    manifest = read_json(named("oracles-combined-493b199-manifest.json"))
    require(run["tag"] == "WZAUDIT" and run["schema"] == 2, "audit schema differs")
    require(all(run[key] is True for key in ("complete", "binary_stable", "compiler_inputs_stable")), "incomplete/unstable audit")
    require(run["timeout"] == 120 and len(run["records"]) == len(run["selection"]) == 82, "audit population/budget differs")
    require(run["provenance"]["source_binding"] == "built-from-recorded-inputs", "audit binary is unattested")
    require(run["provenance"]["compiler_inputs"] == compiler and run["provenance"]["git_head"]["stdout"].strip() == base, "audit compiler identity differs")
    require(readback["run"]["sha256"] == sha(run_data) and readback["compiler_inputs"]["sha256"] == compiler["sha256"], "audit readback differs")
    require(readback["binary"]["sha256"] == run["provenance"]["binary"]["sha256"], "audit binary hash differs")
    require(independent["compiler"]["binary_sha256"] == run["provenance"]["binary"]["sha256"], "independent binary binding differs")
    require([row["dir"] + "/" + row["file"] for row in run["records"]] == run["selection"] and len(set(run["selection"])) == 82, "audit selection differs")
    counts = 0
    for row in run["records"]:
        require(row["dir"] == "problems" and row["outcome"] == "pass" and row["source_stable"] and not row.get("reused_from"), "audit case is not a fresh pass")
        require(not row["any_panic"] and not row["any_timeout"] and row["divergence"] is False, "audit case failed")
        require(set(row["steps"]) == {"fmt", "check", "test_vm", "test_tw"}, "audit step population differs")
        for step in row["steps"].values():
            require(step["exit"] == 0 and not any(step.get(key) for key in ("timeout", "error", "panic", "protocol_error")), "audit step failed")
        diagnostics = read_json(row["steps"]["check"]["stdout"])
        require(diagnostics == row["steps"]["check"]["parsed"] and all(item["severity"] not in ("error", "warning") for item in diagnostics), "audit diagnostics differ")
        vm = read_json(row["steps"]["test_vm"]["stdout"])
        tree = read_json(row["steps"]["test_tw"]["stdout"])
        require(vm == tree == row["steps"]["test_vm"]["parsed"] == row["steps"]["test_tw"]["parsed"], "audit raw arrays differ")
        require(vm and len(vm) == row["test_count"] and all(test["passed"] is True and test["report"] is None for test in vm), "audit test result differs")
        require(row["steps"]["test_vm"]["stderr"] == row["steps"]["test_tw"]["stderr"], "audit backend stderr differs")
        counts += len(vm)
    require(counts == 390, "audit block total differs")
    require(manifest["compiler_inputs_sha256"] == compiler["sha256"] and len(manifest["problems"]) == 150, "dated manifest identity differs")
    require(collections.Counter(row["verification"]["status"] for row in manifest["problems"]) == {"pass": 82, "not-run": 68}, "dated manifest result differs")
    require(sum(len(row["verification"]["observations"]) for row in manifest["problems"]) == independent["reconciliation"]["total_observations"], "dated observation population differs")
    for row in manifest["problems"]:
        current = [item for item in row["verification"]["observations"] if item["current_compiler"] and item["artifact_status"] == "matching"]
        if row["present"]:
            require(len(current) == 1 and current[0]["run_sha256"] == sha(run_data), "dated current observation differs")
            require(current[0]["record"]["source_sha256"] == row["source_sha256"] and row["verification"]["timeout_seconds"] == 120, "dated source/budget differs")
        else:
            require(not current, "absent case has current verification")


def verify(root, repository=None):
    inventory_path = local(root, "archive.json")
    inventory = read_json(inventory_path.read_bytes())
    require(inventory["schemaVersion"] == 1, "unsupported schema")
    expected = inventory["files"]
    actual = set()
    for path in root.rglob("*"):
        name = path.relative_to(root).as_posix()
        local(root, name)
        if path.is_file() and path != inventory_path:
            actual.add(name)
    require(actual == set(expected), f"inventory differs: extra={sorted(actual-set(expected))}, missing={sorted(set(expected)-actual)}")
    raw = {}
    for name, record in expected.items():
        stored = local(root, name).read_bytes()
        identity(stored, record["bytes"], record["sha256"], name)
        require(record["encoding"] in ("gzip", "identity"), "unknown encoding")
        data = gzip.decompress(stored) if record["encoding"] == "gzip" else stored
        logical = record["rawPath"]
        local(root, logical)
        require(logical not in raw, "duplicate decoded path")
        identity(data, record["rawBytes"], record["rawSha256"], logical)
        raw[logical] = data
    require(sum(row["bytes"] for row in expected.values()) == inventory["storedBytes"], "stored byte total differs")
    require(sha(json.dumps(expected, sort_keys=True, separators=(",", ":")).encode()) == inventory["payloadInventorySha256"], "inventory aggregate differs")

    composition = read_json(raw["composition.json"])
    gate = read_json(raw["packet/full-gate/gate.json"])
    compiler = read_json(raw["packet/full-gate/compiler-inputs.json"])
    base = composition["base"]
    require(base == inventory["baseCommit"] == gate["base"], "base identity differs")
    mapping = {row["file"]: row["sha256"] for row in compiler["files"]}
    require(len(mapping) == len(compiler["files"]) == composition["compilerInputs"]["paths"] == 1548, "compiler population differs")
    require(aggregate(compiler["files"]) == compiler["sha256"] == gate["compilerInputsSha256"] == composition["compilerInputs"]["sha256"], "compiler aggregate differs")
    require(gate["compilerInputsStable"] and [row["name"] for row in gate["checks"]] == ["fmt", "clippy", "test"], "gate state/order differs")
    for check in gate["checks"]:
        require(check["exit"] == 0 and sha(raw[f"packet/full-gate/{check['name']}.log"]) == check["logSha256"], "gate log/result differs")
    rows = re.findall(rb"test result: (ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored", raw["packet/full-gate/test.log"])
    counts = {key: sum(int(row[i+1]) for row in rows) for i, key in enumerate(("passed", "failed", "ignored"))}
    require(counts == gate["tests"] == {"passed": 1515, "failed": 0, "ignored": 3} and len(rows) == gate["testGroups"] == 67, "combined gate recount differs")
    feature_check = read_json(raw["packet/stack-profile-clippy/readback.json"])
    require(feature_check["command"] == ["cargo", "clippy", "--all-targets", "--features", "stack-profile", "--locked", "--", "-D", "warnings"], "feature Clippy command differs")
    require(feature_check["exit"] == 0 and feature_check["logSha256"] == sha(raw["packet/stack-profile-clippy/clippy.log"]), "feature Clippy result/log differs")
    require(feature_check["compilerInputMap"] == "../full-gate/compiler-inputs.json" and feature_check["compilerInputsSha256"] == compiler["sha256"], "feature Clippy compiler map differs")
    require(feature_check["compilerInputsCheckedBeforeAndAfter"] is True and feature_check["compilerInputCount"] == 1548, "feature Clippy input readback differs")
    observations = raw["packet/full-gate/core-observations.json"]
    core_review = read_json(raw["packet/core-independent-readback.json"])
    require(sha(observations) == gate["coreObservationsSha256"] == core_review["captureSha256"], "Core capture identity differs")
    cases = read_json(observations)
    require(len(cases) == core_review["observations"] == 96, "Core observation population differs")
    require(len({row["seed"] for row in cases}) == core_review["distinctCases"] == 48 and core_review["executions"] == 192, "Core execution population differs")
    require(len({(row["seed"], row["spelling"]) for row in cases}) == 96, "duplicate Core observation")
    for row in cases:
        require(row["tree"] == row["vm"] == row["expected"]["output"], "Core observation differs")
    require(collections.Counter(row["spelling"] for row in cases) == {"Operators": 48, "Conditional": 48}, "Core spelling population differs")

    components = {}
    for owner, record in composition["components"].items():
        data = raw[record["copy"]]
        identity(data, record["bytes"], record["sha256"], record["copy"])
        component = read_json(data)
        require(component.get("baseCommit", component.get("base")) == base, "component base differs")
        components[owner] = component
        storage, encoding, size, digest, stored_size, stored_digest = component_entry(owner, component, record["patch"]["entry"])
        require((storage, encoding, size, digest, stored_size, stored_digest) == tuple(record["patch"][key] for key in ("storage", "encoding", "bytes", "sha256", "storedBytes", "storedSha256")), "component patch binding differs")
    require(set(components) == {"scalar", "core", "validator"}, "component population differs")
    verify_component_review(raw, composition, components)
    require(read_json(raw["packet/scalar-archive-readback.json"])["archiveSha256"] == composition["components"]["scalar"]["sha256"], "scalar review inventory differs")
    core_import = read_json(raw["packet/core-import.json"])
    validator_import = read_json(raw["packet/validator-import.json"])
    require(core_import["patchSha256"] == composition["components"]["core"]["patch"]["sha256"] and validator_import["patchSha256"] == composition["components"]["validator"]["patch"]["sha256"], "import patch identity differs")
    require(sha(observations) == components["core"]["files"]["final-gate/observations.json"]["sha256"], "combined/isolated Core captures differ")
    for field, entry in (("expectedBeforeRunSha256", "sensitivity/expected-before-run.json"), ("actualSha256", "sensitivity/observations.json")):
        require(core_review["mutation"][field] == components["core"]["files"][entry]["sha256"], "Core sensitivity review binding differs")
    bindings = {row["file"]: row for row in composition["compilerBindings"]}
    require(len(bindings) == len(composition["compilerBindings"]) == 11, "compiler overlay population differs")
    require(collections.Counter(row["kind"] for row in bindings.values()) == {"added": 8, "modified": 3}, "compiler overlay kind counts differ")
    for name, row in bindings.items():
        require(mapping[name] == row["sha256"], "compiler binding differs")
    for name, row in core_import["sourceHashes"].items():
        if name.startswith("crates/"):
            require(bindings[name]["owner"] == "core" and mapping[name] == row["sha256"], "Core imported source differs")
    for row in validator_import["files"]:
        require(bindings[row["file"]]["owner"] == "validator" and mapping[row["file"]] == row["sha256"], "validator imported source differs")
    index = composition["coreIndex"]
    require(index["componentSha256"] == core_import["sourceHashes"][index["path"]]["sha256"], "isolated Core index identity differs")
    require(sha(raw[index["compositionPatch"]]) == index["compositionPatchSha256"], "Core index composition differs")
    audit_review = verify_audit_review(raw, composition, compiler, base)

    if repository:
        rebuilt = {}
        patch_data = {}
        for owner, record in composition["components"].items():
            require(local(repository, record["path"]).read_bytes() == raw[record["copy"]], "external component inventory differs")
            patch = component_bytes(repository, record, components[owner], owner, record["patch"]["entry"])
            patch_data[owner] = patch_files(patch)
        names = list(dict.fromkeys([*mapping, *(name for files in patch_data.values() for name in files)]))
        blobs = git_blobs(repository, base, names)
        for owner, files in patch_data.items():
            for name, lines in files.items():
                require(name not in rebuilt, "overlapping component source")
                rebuilt[name] = apply_hunks(blobs[name] or b"", lines)
        require(len(rebuilt) == 14, "component source population differs")
        for name, row in bindings.items():
            require(sha(rebuilt[name]) == row["sha256"], "component/compiler postimage differs")
        unchanged = [name for name in mapping if name not in bindings]
        require(len(unchanged) == composition["compilerInputs"]["unchanged_base_paths"] == 1537, "unchanged compiler population differs")
        require(all(blobs[name] is not None and sha(blobs[name]) == mapping[name] for name in unchanged), "unchanged base compiler source differs")
        for row in composition["nonCompilerSources"]:
            identity(rebuilt[row["path"]], row["bytes"], row["sha256"], row["path"])
        identity(rebuilt[index["path"]], index["componentBytes"], index["componentSha256"], "component Core index")
        index_patch = patch_files(raw[index["compositionPatch"]])
        require(set(index_patch) == {index["path"]}, "Core index patch population differs")
        final_index = apply_hunks(rebuilt[index["path"]], index_patch[index["path"]])
        identity(final_index, index["bytes"], index["sha256"], "merged Core index")
        raw_test = component_bytes(repository, composition["components"]["validator"], components["validator"], "validator", "payload/source/crates/wizc/src/vm/verify/tests.rs.gz")
        imported_test = next(row for row in validator_import["files"] if row["file"].endswith("verify/tests.rs"))
        require(sha(raw_test) == imported_test["ownerRawSha256"] and imported_test["lineEndingNormalization"], "validator owner bytes differ")
        require(raw_test.replace(b"\r\n", b"\n") == rebuilt[imported_test["file"]], "validator normalization differs")
        component_capture = component_bytes(repository, composition["components"]["core"], components["core"], "core", "final-gate/observations.json")
        require(component_capture == observations, "original/combined Core capture bytes differ")
        references = {}
        for record in composition["references"]:
            data = local(repository, record["path"]).read_bytes()
            identity(data, record["bytes"], record["sha256"], record["path"])
            require(record["path"] not in references, "duplicate external reference")
            references[record["path"]] = data
        verify_audit(references, compiler, base, audit_review)
    return {"payloads": len(expected), "compilerInputs": 1548, "compilerOverlay": 11, "tests": counts, "coreObservations": 96, "auditFiles": 82 if repository else None, "componentSourcesReconstructed": 14 if repository else None, "repositoryReferencesChecked": repository is not None}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description="Verify combined evidence without executing retained compiler, oracle or mutation source.")
    parser.add_argument("--repository", type=Path, help="also read base/component patches and linked audit artifacts")
    args = parser.parse_args()
    print(json.dumps(verify(Path(__file__).resolve().parent, args.repository.resolve() if args.repository else None)))
