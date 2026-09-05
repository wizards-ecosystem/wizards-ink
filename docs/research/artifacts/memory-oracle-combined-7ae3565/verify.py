import collections
import gzip
import json
from pathlib import Path, PureWindowsPath
import re
import subprocess

from integrity import aggregate, apply_hunks, git_blobs, identity, local, patch_files, read_json, require, sha

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[3]
BASE = "7ae3565d3df32b781980f3793d98694a20127b96"
FORBIDDEN = {"ROADMAP.md", "STATUS.md", "docs/formal/core-index.md", "evals/leetcode/problems/manifest.json", "evals/leetcode/results/reconciliation.md"}


def verify():
    inventory = read_json((HERE / "archive.json").read_bytes())
    actual = set()
    for path in HERE.rglob("*"):
        require(not path.is_symlink() and not getattr(path, "is_junction", lambda: False)(), "linked archive path")
        if path.is_file() and path != HERE / "archive.json":
            actual.add(path.relative_to(HERE).as_posix())
    require(actual == set(inventory["files"]), "actual archive inventory differs")
    for name, entry in inventory["files"].items():
        identity(local(HERE, name).read_bytes(), entry["bytes"], entry["sha256"], name)
    composition = read_json((HERE / "composition.json").read_bytes())
    require(composition["base"] == inventory["base"] == BASE, "test base differs")
    git_names = set()

    def collect(value):
        if isinstance(value, dict):
            if value.get("kind") == "git":
                require(value["commit"] == BASE, "non-base Git reconstruction")
                local(ROOT, value["path"])
                git_names.add(value["path"])
            for child in value.values():
                collect(child)
        elif isinstance(value, list):
            for child in value:
                collect(child)

    collect(composition)
    compiler_names = None
    blobs = git_blobs(ROOT, BASE, sorted(git_names))

    def resolve(ref):
        kind = ref["kind"]
        if kind == "logical":
            target = composition["logicalFiles"][ref["name"]]
            require(target["kind"] != "logical", "recursive logical reference")
            return resolve(target)
        if kind == "git":
            data = blobs[ref["path"]]
            require(data is not None, "missing Git source")
        else:
            require(kind in {"local", "file"}, "unknown reference kind")
            if kind == "file":
                require(ref["path"] not in FORBIDDEN and not ref["path"].startswith("target/"), "mutable historical reference")
            source = HERE if kind == "local" else ROOT
            stored = local(source, ref["path"]).read_bytes()
            identity(stored, ref["stored_bytes"], ref["stored_sha256"], ref["path"])
            require(ref["encoding"] in {"gzip", "identity"}, "unknown encoding")
            data = gzip.decompress(stored) if ref["encoding"] == "gzip" else stored
        identity(data, ref["bytes"], ref["sha256"], ref.get("path", "reference"))
        return data

    raw = {name: resolve(ref) for name, ref in composition["logicalFiles"].items()}
    record = lambda name: read_json(raw[name])
    memory_archive = read_json(resolve(composition["components"]["memory"]))
    require(sha(resolve(composition["components"]["memory"])) == "e10136520fb0ebeae998cf6167a2f70697b353c403d6f5b3ac85a74976520706", "memory archive anchor")
    preceding = read_json(resolve(composition["components"]["precedingCombined"]))
    require(resolve(composition["helperProvenance"]) == (HERE / "integrity.py").read_bytes(), "copied helper provenance")
    imported = record("import.json")
    patch = resolve(composition["memoryPatch"])
    require(sha(patch) == imported["patchSha256"] == memory_archive["files"]["accepted.patch"]["sha256"], "memory patch identity")
    compiler = record("full-gate/compiler-inputs-before.json")
    require(raw["full-gate/compiler-inputs-before.json"] == raw["full-gate/compiler-inputs-after.json"], "full-gate maps differ")
    require(record("reviewed82/compiler-inputs.json") == compiler, "audit compiler map differs")
    require(len(compiler["files"]) == len({r["file"] for r in compiler["files"]}) == 1551, "compiler population")
    require(aggregate(compiler["files"]) == compiler["sha256"] == composition["compiler"]["sha256"] == "23bb371292b42b66e0d2cde338b43b6c5bbfc4de44f7c5892faf1127d8d41a8d", "compiler aggregate")
    compiler_names = [row["file"] for row in compiler["files"]]
    base_sources = git_blobs(ROOT, BASE, compiler_names)
    changes = {row["file"]: row for row in composition["compiler"]["overlay"]}
    patches = patch_files(patch)
    require(set(changes) == set(patches) == {x["file"] for x in imported["files"]}, "overlay ownership")
    require(collections.Counter(x["kind"] for x in changes.values()) == {"modified": 2, "added": 3}, "overlay kind counts")
    for row in compiler["files"]:
        name = row["file"]
        source = base_sources[name]
        if name in changes:
            change = changes[name]
            require((sha(source) if source is not None else None) == change["base_sha256"], "overlay preimage")
            require((source is None) == (change["kind"] == "added"), "added versus modified source")
            source = apply_hunks(source or b"", patches[name])
            identity(source, change["bytes"], change["sha256"], name)
            require(change["sha256"] == next(x["rootSha256"] for x in imported["files"] if x["file"] == name), "import postimage")
        require(source is not None and sha(source) == row["sha256"], "compiler source reconstruction")
    require(len(compiler_names) - len(changes) == composition["compiler"]["unchangedBase"] == 1546, "unchanged source count")
    movement = composition["parentMovement"]
    moved = subprocess.check_output(["git", "-C", str(ROOT), "diff", "--name-only", BASE, movement["headAtIndependentReadback"]]).decode().splitlines()
    require(moved == movement["changedPathsFromBase"] == ["conclave_needs.md"] and movement["compilerInputsAffected"] is False, "parent movement scope")

    gate = record("full-gate/gate.json")
    expected_commands = [["cargo", "fmt", "--all"], ["cargo", "clippy", "--all-targets", "--locked", "--", "-D", "warnings"], ["cargo", "test", "--locked"]]
    require([x["command"] for x in gate["commands"]] == expected_commands, "full gate commands")
    require(gate["base"] == BASE and gate["compilerInputsStable"] is True and gate["compilerInputsSha256"] == compiler["sha256"] and gate["compilerInputCount"] == 1551, "gate map join")
    for row in gate["commands"]:
        require(row["exit"] == 0 and sha(raw["full-gate/" + row["name"] + ".log"]) == row["logSha256"], "gate log/result")
    groups = re.findall(rb"^test result: (?:ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored;", raw["full-gate/tests.log"], re.M)
    counts = {name: sum(int(row[i]) for row in groups) for i, name in enumerate(("passed", "failed", "ignored"))}
    require(counts == gate["tests"] == {"passed": 1518, "failed": 0, "ignored": 3} and len(groups) == gate["testGroups"] == 67, "raw test recount")
    profile = record("stack-profile-clippy/readback.json")
    require(profile["exit"] == 0 and profile["command"] == ["cargo", "clippy", "--all-targets", "--features", "stack-profile", "--locked", "--", "-D", "warnings"], "profile Clippy command/result")
    require(profile["compilerInputsCheckedBeforeAndAfter"] is True and profile["compilerInputCount"] == 1551 and profile["compilerInputsSha256"] == compiler["sha256"] and profile["logSha256"] == sha(raw["stack-profile-clippy/clippy.log"]), "profile input/log join")

    for name, ref in composition["memoryCaptureJoins"].items():
        require(raw["full-gate/memory-observations/" + name] == resolve(ref), "combined versus isolated memory capture")
        item = memory_archive["files"]["full-01/observations/" + name]
        require(ref["sha256"] == item["sha256"] and ref["bytes"] == item["bytes"], "memory inventory capture join")
    expected = record("full-gate/memory-observations/expected-before.json")
    observed = record("full-gate/memory-observations/observations.json")
    coverage = record("full-gate/memory-observations/coverage.json")
    require(len(expected) == len(observed) == coverage["pairs"] == 24, "memory finite population")
    require(collections.Counter(x["family"] for x in expected) == coverage["families"], "memory families")
    for before, after in zip(expected, observed):
        require(before["case"] == after["case"] and before["expected"] == after["before"]["observation"] == after["after"]["observation"], "memory expected observation")
    require(raw["full-gate/core-observations.json"] == resolve(composition["coreCaptureJoin"]), "Core capture changed")
    require(len(record("full-gate/core-observations.json")) == 96, "Core population")
    core_item = preceding["files"]["packet/full-gate/core-observations.json.gz"]
    require(core_item["rawSha256"] == composition["coreCaptureJoin"]["sha256"], "prior Core inventory join")
    positive = record("positive-review.json")
    require(positive["pairs"] == 24 and positive["observationsSha256"] == sha(raw["full-gate/memory-observations/observations.json"]), "positive review join")
    require(record("archive-readback.json")["archiveSha256"] == composition["components"]["memory"]["sha256"], "root component readback join")

    snapshot_map = record("audit-independent-inputs.json")
    bindings = composition["snapshotReconstruction"]
    require([x["original"] for x in bindings] == snapshot_map["inputs"] and len(bindings) == 143, "original input inventory changed")
    require(len({x["original"]["stored"] for x in bindings}) == 139, "original stored object count")
    snapshots = {}
    for item in bindings:
        original = item["original"]
        require(original["path"] not in snapshots, "duplicate snapshot path")
        data = resolve(item["reconstruction"])
        identity(data, original["bytes"], original["sha256"], original["path"])
        snapshots[original["path"]] = data
    readback = record("audit-independent-readback.json")
    require(readback["status"] == "pass" and readback["compiler"]["sha256"] == compiler["sha256"], "independent result join")
    require(readback["input_snapshot"]["sha256"] == sha(raw["audit-independent-inputs.json"]) and readback["readback"]["verification_script"]["sha256"] == sha(raw["audit-independent-readback.py"]), "independent script/input map join")
    for item in snapshot_map["documentation_context"]:
        require(item["readback_sha256"] == sha(snapshots[item["path"]]), "captured documentation identity")

    external = {path: resolve(ref) for path, ref in composition["externalAudit"].items()}
    run_name = "evals/leetcode/results/memory-oracle-reviewed82-2026-09-05.json"
    run = read_json(external[run_name])
    run_hash = sha(external[run_name])
    require(run_hash == "e4c6111f3bd96bd07b3a07e4c12216ae8b53e3ea8002652c9d602979b4427ee5", "fresh run identity")
    manifest = read_json(external["evals/leetcode/results/memory-oracle-7ae3565-manifest.json"])
    require(snapshots["evals/leetcode/problems/manifest.json"] == external["evals/leetcode/results/memory-oracle-7ae3565-manifest.json"], "live-name snapshot to dated manifest")
    require(snapshots["evals/leetcode/results/reconciliation.md"] == external["evals/leetcode/results/memory-oracle-7ae3565-reconciliation.md"], "live-name snapshot to dated reconciliation")
    previous = record("reviewed82/previous-manifest.json")
    require(raw["reviewed82/previous-manifest.json"] == external["evals/leetcode/results/oracles-combined-493b199-manifest.json"], "previous dated manifest")
    require(run["provenance"]["compiler_inputs"] == compiler and run["provenance"]["source_binding"] == "built-from-recorded-inputs", "build source binding")
    require(run["provenance"]["git_head"]["stdout"].strip() == BASE and all(run[x] is True for x in ("complete", "binary_stable", "compiler_inputs_stable")), "run base/stability")
    require(run["provenance"]["binary"]["sha256"] == readback["compiler"]["binary_sha256"] == "bd092101a2e4bf75f437860166e4f346a188500d823952fccad658e67e607f06", "recorded binary identity")
    commands = record("reviewed82/commands.json")
    for item in commands["commands"]:
        require(item["exit"] == 0 and item["logSha256"] == sha(raw["reviewed82/" + item["log"]]), "suite command log")
    require(commands["runSha256"] == run_hash and commands["compilerInputsSha256"] == compiler["sha256"] and commands["compilerInputsStable"] is True, "suite map/run join")
    before_inputs = record("reviewed82/inputs-before.json")
    require(len(before_inputs["sources"]) == 82 and len(before_inputs["reviews"]) == 23 and run["timeout"] == before_inputs["timeout_seconds_per_process"] == 120 and before_inputs["reuse"] is False, "fresh audit population")
    for path, digest in before_inputs["reviews"].items():
        require(sha(snapshots[path]) == digest, "unchanged review source")
    catalog = read_json(snapshots["evals/leetcode/problems/catalog.json"])
    require(len(catalog["problems"]) == len(manifest["problems"]) == 150 and manifest["catalog_sha256"] == before_inputs["catalog"]["sha256"] == sha(snapshots["evals/leetcode/problems/catalog.json"]), "catalog identity")
    require(len(run["records"]) == len({r["file"] for r in run["records"]}) == 82, "run population")
    totals = collections.Counter()
    for case in run["records"]:
        path = "evals/leetcode/problems/" + case["file"]
        source = snapshots[path]
        require(sha(source) == case["source_sha256"] == before_inputs["sources"][path]["sha256"], "case source identity")
        names = [json.loads('"' + name + '"').replace("{{", "{").replace("}}", "}") for name in re.findall(r'(?m)^test\s+"((?:[^"\\]|\\.)*)"\s*\{', source.decode())]
        require(len(names) == case["test_count"] == before_inputs["sources"][path]["test_blocks"], "source test names/count")
        require(case["outcome"] == "pass" and case["source_stable"] is True and case["divergence"] is False and not case.get("reused") and not case["tests_failed"], "fresh case outcome")
        require(set(case["steps"]) == {"fmt", "check", "test_vm", "test_tw"}, "four process observations")
        expected_step = {"fmt": ["fmt", "--check"], "check": ["check", "--deny-warnings", "--format", "json"], "test_vm": ["test", "--json"], "test_tw": ["test", "--tree-walk", "--json"]}
        parsed = {}
        for name, step in case["steps"].items():
            require(step["exit"] == 0 and step["timeout"] is False and step["panic"] is False and step["error"] is None and not step.get("protocol_error") and step["stderr"] == "", "raw process contract")
            expected_source = str(PureWindowsPath(step["cwd"]) / path)
            require(step["command"] == [run["provenance"]["binary"]["path"], *expected_step[name], expected_source], "raw case command")
            if name == "fmt":
                require(step["stdout"] == "", "format stdout")
            else:
                parsed[name] = read_json(step["stdout"])
                require(parsed[name] == step["parsed"], "raw parse join")
                if name == "check":
                    require(parsed[name] == [], "checker diagnostics")
                else:
                    require([x["test"] for x in parsed[name]] == names and all(x["passed"] is True and x["report"] is None for x in parsed[name]), "ordered source/results")
                    totals[name] += len(parsed[name])
        require(parsed["test_vm"] == parsed["test_tw"], "ordered backend output mismatch")
    require(totals == {"test_vm": 390, "test_tw": 390}, "backend result counts")
    history = {ref["path"]: read_json(resolve(ref)) for ref in composition["historicalRuns"]}
    require(len(history) == 35, "historical raw-run population")
    old_count = new_count = refreshed = added = 0
    by_old = {entry["id"]: entry for entry in previous["problems"]}
    for entry in manifest["problems"]:
        old = by_old[entry["id"]]
        require({k: v for k, v in entry.items() if k != "verification"} == {k: v for k, v in old.items() if k != "verification"}, "author/catalog/review fields changed")
        key = lambda x: (x["run_sha256"], x["record"]["dir"], x["record"]["file"])
        old_obs = {key(x): x for x in old["verification"]["observations"]}
        new_obs = {key(x): x for x in entry["verification"]["observations"]}
        old_count += len(old_obs)
        new_count += len(new_obs)
        require(len(new_obs) == len(entry["verification"]["observations"]), "duplicate history")
        for k, item in old_obs.items():
            now = new_obs[k]
            require({a: b for a, b in item.items() if a != "current_compiler"} == {a: b for a, b in now.items() if a != "current_compiler"}, "historical observation changed")
            refreshed += item["current_compiler"] != now["current_compiler"]
            require(now["current_compiler"] is False, "historical freshness")
            payload = history["evals/leetcode/" + now["run"]]
            matches = [r for r in payload["records"] if (r["dir"], r["file"]) == (now["record"]["dir"], now["record"]["file"])]
            require(len(matches) == 1 and {a: matches[0].get(a) for a in now["record"]} == now["record"], "raw historical observation join")
        fresh = [v for k, v in new_obs.items() if k not in old_obs]
        added += len(fresh)
        require(len(fresh) == int(entry["present"]), "new observation count")
        if fresh:
            require(fresh[0]["run_sha256"] == run_hash and fresh[0]["current_compiler"] is True and entry["verification"]["status"] == "pass", "current observation")
        else:
            require(entry["verification"]["status"] == "not-run", "missing implementation credit")
    require((old_count, new_count, added, refreshed) == (478, 560, 82, 82), "history totals")

    hosted = record("hosted-readback/readback.json")
    require(hosted["head"] == BASE and record("hosted-readback/pr10.json")["headRefOid"] == BASE and record("hosted-readback/pr10.json")["isDraft"] is True and record("hosted-readback/repository.json")["visibility"] == "PRIVATE", "hosted source/profile")
    jobs = []
    for run_id in ("33979417533", "33979417700"):
        data = record("hosted-readback/run-" + run_id + "-jobs.json")
        require(data["total_count"] == len(data["jobs"]), "hosted job count")
        for job in data["jobs"]:
            require(job["head_sha"] == BASE and job["steps"] == [], "hosted steps/source")
            jobs.append({"run": run_id, "job": job["id"], "name": job["name"], "conclusion": job["conclusion"], "steps": len(job["steps"])})
    require(jobs == hosted["jobs"] and len(jobs) == 14, "hosted readback raw joins")
    for job_id in ("101341821480", "101341822049"):
        annotation = record("hosted-readback/annotations-" + job_id + ".json")
        require(len(annotation) == 1 and "job was not started" in annotation[0]["message"] and "spending limit" in annotation[0]["message"], "billing annotation")
    return {"status": "pass", "compilerInputs": 1551, "unchangedBase": 1546, "modified": 2, "added": 3, "gate": counts, "groups": 67, "memoryPairs": 24, "coreRowsUnchanged": 96, "auditProcesses": 328, "auditBlocksPerBackend": 390, "history": [478, 560], "snapshotRawReconstructions": 143, "hostedExecutedSteps": 0}


if __name__ == "__main__":
    print(json.dumps(verify(), sort_keys=True))
