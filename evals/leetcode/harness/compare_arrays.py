"""WZAUDIT: source-bound comparisons for the eight integer-array contracts."""

import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import re
import statistics
import sys

from array_oracles import IDS, cases, strict, validate_output
from evidence import REPO, SUITE, compiler_identity, executable, run, sha256, stamp, successful, write_json

ARRAYS = SUITE / "comparisons" / "arrays"
LANGUAGES = {"wizzy": "wzi", "python": "py", "go": "go", "rust": "rs"}


def primary_solver(source):
    start = source.index("fn ")
    depth = 0
    for i in range(source.index("{", start), len(source)):
        depth += (source[i] == "{") - (source[i] == "}")
        if not depth:
            return source[start:i + 1]
    raise ValueError("unterminated original solver")


def load_contract(path=ARRAYS / "contract.json"):
    document = json.loads(Path(path).read_text(encoding="utf-8"))
    strict(document, {"tag", "schema", "denominator", "original_catalog_sha256",
                      "original_manifest_sha256", "problems"}, "comparison contract")
    if document["tag"] != "WZAUDIT" or type(document["schema"]) is not int or document["schema"] != 1 or type(document["denominator"]) is not int or document["denominator"] != 150:
        raise ValueError("unsupported comparison contract or denominator")
    for name in ("catalog", "manifest"):
        if sha256(SUITE / "problems" / f"{name}.json") != document[f"original_{name}_sha256"]:
            raise ValueError(f"original {name} changed")
    if not isinstance(document["problems"], list):
        raise ValueError("problem inventory must be a list")
    identities = []
    for row in document["problems"]:
        strict(row, {"id", "directory", "source", "source_sha256", "solver", "solver_sha256",
                     "statement", "prior_reviews"}, "problem contract")
        if type(row["id"]) is not int or row["id"] not in IDS or row["id"] in identities:
            raise ValueError("invalid or duplicate problem identity")
        identities.append(row["id"])
        expected_directory = f"lc{row['id']:04d}_"
        if not isinstance(row["directory"], str) or not re.fullmatch(expected_directory + "[a-z_]+", row["directory"]):
            raise ValueError("noncanonical comparison directory")
        source = SUITE / "problems" / (row["directory"] + ".wzi")
        if row["source"] != source.relative_to(REPO).as_posix() or sha256(source) != row["source_sha256"]:
            raise ValueError("original source binding changed")
        body = primary_solver(source.read_bytes().decode("utf-8"))
        if hashlib.sha256(body.encode()).hexdigest() != row["solver_sha256"] or not body.startswith(f"fn {row['solver']}(" ):
            raise ValueError("original solver binding changed")
        if not isinstance(row["statement"], str) or not row["statement"].startswith("https://leetcode.com/problems/"):
            raise ValueError("missing primary statement")
        if not isinstance(row["prior_reviews"], list) or not row["prior_reviews"]:
            raise ValueError("missing retained review")
        for review in row["prior_reviews"]:
            strict(review, {"path", "sha256"}, "retained review")
            if sha256(REPO / review["path"]) != review["sha256"]:
                raise ValueError("retained review binding changed")
    if set(identities) != set(IDS):
        raise ValueError("contract must name exactly eight problems")
    return document


def check_drivers(contract):
    bindings = {}
    for problem in contract["problems"]:
        original = primary_solver((REPO / problem["source"]).read_bytes().decode("utf-8"))
        for language, extension in LANGUAGES.items():
            path = ARRAYS / problem["directory"] / ("main." + extension)
            if not path.is_file():
                raise ValueError(f"missing {language} driver: {path}")
            if language == "wizzy" and primary_solver(path.read_bytes().decode("utf-8")) != original:
                raise ValueError(f"changed Wizzy solver: {path}")
            bindings[path.relative_to(REPO).as_posix()] = sha256(path)
    helper = SUITE / "harness" / "rust_allocation.rs"
    if not helper.is_file():
        raise ValueError("missing shared Rust observer")
    bindings[helper.relative_to(REPO).as_posix()] = sha256(helper)
    return bindings


def encode_cases(selected):
    return "".join(" ".join(map(str, [row["parameter"], *row["numbers"]])) + "\n" for row in selected)


def parse_output(text, count):
    lines = text.splitlines()
    if len(lines) != count:
        raise ValueError(f"expected {count} result rows, received {len(lines)}")
    outputs = []
    for line in lines:
        fields = line.split(" ")
        if not fields or fields[0] != "R":
            raise ValueError("result rows must begin R")
        if fields[1:] == ["none"]:
            outputs.append(None)
        else:
            if any(not re.fullmatch(r"-?(0|[1-9][0-9]*)", value) for value in fields[1:]):
                raise ValueError("malformed integer result")
            outputs.append([int(value) for value in fields[1:]])
    return outputs


def assess(selected, text):
    outputs = parse_output(text, len(selected))
    for row, output in zip(selected, outputs):
        analytic = row["analytic"]["answer"] if row["analytic"] is not None else None
        try:
            validate_output(row["problem"], row["numbers"], row["parameter"], output,
                            original=row["domain"] == "original", analytic=analytic)
        except ValueError as error:
            raise ValueError(f"{row['name']}: {error}") from error
    return {"rows": len(outputs), "original": sum(x["domain"] == "original" for x in selected),
            "extensions": sum(x["domain"] == "extension" for x in selected),
            "output_integer_count": sum(len(x) for x in outputs if x is not None)}


def inventory():
    contract = load_contract()
    selected = cases(json.loads((ARRAYS / "cases.json").read_text(encoding="utf-8")))
    return contract, selected


def tool_identity(path, version_args):
    path = executable(path)
    version = run([path, *version_args], 30)
    if not successful(version):
        raise ValueError(f"tool version refused: {version}")
    return {"path": path, "sha256": sha256(path), "version": version}


def rust_tool(name):
    located = run([executable("rustup"), "which", name], 30)
    if not successful(located):
        raise ValueError(f"cannot resolve pinned {name}: {located}")
    return tool_identity(located["stdout"].strip(), ["-Vv"] if name == "rustc" else ["--version"])


def stable_tools(tools):
    return all(sha256(value["path"]) == value["sha256"] for value in tools.values())


def input_bindings():
    files = [ARRAYS / "contract.json", ARRAYS / "cases.json"]
    files.extend(SUITE / "harness" / name for name in
                 ("compare_arrays.py", "array_oracles.py", "evidence.py", "rust_allocation.rs"))
    files.extend(ARRAYS / "observer" / name for name in ("Cargo.toml", "Cargo.lock", "src/main.rs"))
    return {path.relative_to(REPO).as_posix(): sha256(path) for path in files if path.is_file()}


def build_drivers(output, timeout, resume=None):
    if output.exists():
        raise ValueError("build receipt already exists")
    contract = load_contract()
    bindings = check_drivers(contract)
    target = REPO / "target" / "array-comparisons"
    target.mkdir(parents=True, exist_ok=True)
    tools = {"rustc": rust_tool("rustc"), "cargo": rust_tool("cargo"),
             "go": tool_identity("go", ["version"]),
             "python": tool_identity(sys.executable, ["--version"])}
    environment = {name: os.environ.get(name) for name in
                   ("RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "RUSTC_WRAPPER", "CARGO_BUILD_TARGET", "GOFLAGS")}
    if any(environment.values()):
        raise ValueError("clear unrecorded build overrides before comparison builds")
    os.environ["CARGO_BUILD_JOBS"] = "1"
    os.environ["RUSTC"] = tools["rustc"]["path"]
    os.environ["GO111MODULE"] = "off"
    os.environ["GOWORK"] = "off"
    go_env = run([tools["go"]["path"], "env", "-json", "GOOS", "GOARCH", "GOVERSION",
                  "GOROOT", "GOEXPERIMENT", "CGO_ENABLED"], 30)
    if not successful(go_env):
        raise ValueError("Go target identity unavailable")
    record = {"tag": "WZAUDIT", "schema": 1, "complete": False, "tools": tools,
              "source_bindings": bindings, "compiler_inputs": compiler_identity(),
              "build_environment": dict(environment, CARGO_BUILD_JOBS="1", RUSTC=tools["rustc"]["path"],
                                        GO111MODULE="off", GOWORK="off"),
              "go_environment": go_env, "builds": [], "input_bindings": input_bindings()}
    previous = {}
    if resume is not None:
        prior = json.loads(resume.read_text(encoding="utf-8"))
        if prior.get("tag") != "WZAUDIT" or prior.get("schema") != 1:
            raise ValueError("unsupported build continuation")
        if prior.get("compiler_inputs") != record["compiler_inputs"]:
            raise ValueError("build continuation compiler changed")
        if prior.get("build_environment") != record["build_environment"]:
            raise ValueError("build continuation environment changed")
        for name, tool in tools.items():
            old = prior["tools"][name]
            if old["path"] != tool["path"] or old["sha256"] != tool["sha256"]:
                raise ValueError("build continuation tool changed")
        names = [row["name"] for row in prior["builds"]]
        if len(names) != len(set(names)):
            raise ValueError("duplicate continuation build")
        previous = {row["name"]: row for row in prior["builds"] if row["pass"] is True}
        record["prior_receipt"] = {"path": str(resume), "sha256": sha256(resume)}
        record["reused_builds"] = []
    write_json(output, record)
    before_inputs = record["input_bindings"].copy()

    def build(name, command, binary, source_files):
        before = {str(path.relative_to(REPO)): sha256(path) for path in source_files}
        old = previous.get(name)
        if old is not None and old["sources"] == before:
            if not old["source_stable"] or not successful(old["process"]):
                raise ValueError("passing continuation build inputs were not stable")
            if old["binary"] != str(binary) or sha256(binary) != old["binary_sha256"]:
                raise ValueError("passing continuation executable changed")
            if old["process"]["command"] != [str(part) for part in command]:
                raise ValueError("passing continuation build command changed")
            record["builds"].append(old)
            record["reused_builds"].append(name)
            write_json(output, record)
            return
        result = run(command, timeout)
        row = {"name": name, "process": result, "sources": before,
               "profile": "optimized; separate instrumented executable" if "observe" in name else "optimized",
               "binary": str(binary), "binary_sha256": sha256(binary) if binary.is_file() else None,
               "source_stable": before == {str(path.relative_to(REPO)): sha256(path) for path in source_files}}
        row["pass"] = successful(result) and row["source_stable"] and row["binary_sha256"] is not None
        record["builds"].append(row)
        write_json(output, record)
        if not row["pass"]:
            raise ValueError(f"{name}: build failed; retained {output}")

    helper = SUITE / "harness" / "rust_allocation.rs"
    for problem in contract["problems"]:
        directory = ARRAYS / problem["directory"]
        go = directory / "main.go"
        binary = target / (problem["directory"] + "-go-" + sha256(go)[:16] + ".exe")
        build(f"{problem['id']}-go", [tools["go"]["path"], "build", "-p", "1", "-trimpath", "-o", binary, go], binary, [go])
        rust = directory / "main.rs"
        for mode in ("timing", "observe"):
            binary = target / (problem["directory"] + "-rust-" + mode + "-" + sha256(rust)[:16] + ".exe")
            command = [tools["rustc"]["path"], "--edition=2024", "-Dwarnings", "-O",
                       "--check-cfg", "cfg(allocation_observer)", "--crate-name", f"array_{problem['id']}_{mode}"]
            if mode == "observe":
                command.extend(["--cfg", "allocation_observer", "--check-cfg", "cfg(test)"])
            build(f"{problem['id']}-rust-{mode}", [*command, rust, "-o", binary], binary,
                  [rust, helper] if mode == "observe" else [rust])
    manifest = ARRAYS / "observer" / "Cargo.toml"
    lock = manifest.with_name("Cargo.lock")
    if not lock.exists():
        lock_result = run([tools["cargo"]["path"], "generate-lockfile", "--offline", "--manifest-path", manifest], timeout)
        record["lock_creation"] = lock_result
        write_json(output, record)
        if not successful(lock_result):
            raise ValueError("observer dependency locking failed")
    binary = REPO / "target" / "release" / "wizzy-array-observer.exe"
    build("wizzy-observe", [tools["cargo"]["path"], "build", "--offline", "--locked", "--release",
                           "--jobs", "1", "--manifest-path", manifest, "--target-dir", REPO / "target"],
          binary, [manifest, lock, manifest.parent / "src" / "main.rs"])
    record["input_bindings"] = input_bindings()
    record["complete"] = True
    record["tools_stable"] = stable_tools(tools)
    record["source_stable"] = bindings == check_drivers(contract)
    record["compiler_inputs_stable"] = record["compiler_inputs"] == compiler_identity()
    record["comparison_inputs_stable"] = all(record["input_bindings"].get(key) == digest for key, digest in before_inputs.items())
    write_json(output, record)
    if not all(record[name] for name in ("tools_stable", "source_stable", "compiler_inputs_stable", "comparison_inputs_stable")):
        raise ValueError("build inputs changed")
    return record


def load_builds(path, contract):
    record = json.loads(path.read_text(encoding="utf-8"))
    allowed = {"tag", "schema", "complete", "tools", "source_bindings", "compiler_inputs",
               "build_environment", "go_environment", "builds", "input_bindings", "tools_stable",
               "source_stable", "compiler_inputs_stable", "comparison_inputs_stable"}
    if "lock_creation" in record:
        allowed.add("lock_creation")
    if "prior_receipt" in record:
        allowed.update(("prior_receipt", "reused_builds"))
    strict(record, allowed, "build receipt")
    if record["tag"] != "WZAUDIT" or type(record["schema"]) is not int or record["schema"] != 1 or record["complete"] is not True:
        raise ValueError("unfinished or unsupported build receipt")
    if not all(record[name] is True for name in ("tools_stable", "source_stable", "compiler_inputs_stable", "comparison_inputs_stable")):
        raise ValueError("build stability refused")
    if record["source_bindings"] != check_drivers(contract) or record["input_bindings"] != input_bindings():
        raise ValueError("comparison inputs changed after build")
    if record["compiler_inputs"] != compiler_identity() or not stable_tools(record["tools"]):
        raise ValueError("compiler or tool changed after build")
    validate_build_rows(record["builds"])
    if "prior_receipt" in record:
        strict(record["prior_receipt"], {"path", "sha256"}, "prior build receipt")
        if sha256(record["prior_receipt"]["path"]) != record["prior_receipt"]["sha256"]:
            raise ValueError("prior build evidence changed")
        if not isinstance(record["reused_builds"], list) or not set(record["reused_builds"]) <= {x["name"] for x in record["builds"]}:
            raise ValueError("invalid continued build inventory")
    return record


def validate_build_rows(rows):
    expected = {f"{n}-{language}" for n in IDS for language in ("go", "rust-timing", "rust-observe")} | {"wizzy-observe"}
    if not isinstance(rows, list) or any(not isinstance(x, dict) for x in rows):
        raise ValueError("build inventory must be object rows")
    for row in rows:
        strict(row, {"name", "process", "sources", "profile", "binary", "binary_sha256", "source_stable", "pass"}, "build row")
    if len(rows) != len(expected) or {x["name"] for x in rows} != expected:
        raise ValueError("build receipt is missing or repeats a driver")
    for row in rows:
        if row["pass"] is not True or row["source_stable"] is not True or not successful(row["process"]):
            raise ValueError("failed build cannot establish qualification")
        if not isinstance(row["sources"], dict) or not row["sources"]:
            raise ValueError("build source inputs absent")
        if any(sha256(REPO / source) != digest for source, digest in row["sources"].items()):
            raise ValueError("built source changed")
        if sha256(row["binary"]) != row["binary_sha256"]:
            raise ValueError("built executable changed")


def retain_process(result, folder, name):
    result = dict(result)
    for stream in ("stdout", "stderr"):
        path = folder / (name + "." + stream + ".txt")
        if path.exists():
            raise ValueError("process evidence path already exists")
        path.write_bytes(result[stream].encode("utf-8"))
        result[stream + "_artifact"] = {"path": str(path), "sha256": sha256(path)}
        del result[stream]
    return result


def allocation_rows(language, text, count):
    rows = [json.loads(line) for line in text.splitlines()]
    fields = {
        "python": {"case", "current_tracked_bytes", "peak_tracked_bytes", "boundary"},
        "go": {"case", "mallocs", "frees", "total_alloc_bytes", "heap_alloc_before", "heap_alloc_after", "boundary"},
        "rust": {"case", "allocations", "deallocations", "reallocations", "requested_bytes", "freed_bytes", "boundary"},
    }
    if len(rows) != count or any(not isinstance(row, dict) for row in rows) or [row.get("case") for row in rows] != list(range(count)):
        raise ValueError("incomplete/mismatched allocation rows")
    for row in rows:
        strict(row, fields[language], f"{language} allocation row")
        if not isinstance(row["boundary"], str) or "after input construction" not in row["boundary"]:
            raise ValueError("allocation boundary absent")
        if any(type(value) is not int or value < 0 for key, value in row.items() if key != "boundary"):
            raise ValueError("allocation counters must be nonnegative integers")
        if language == "python" and row["peak_tracked_bytes"] < row["current_tracked_bytes"]:
            raise ValueError("Python peak below current allocation")
    return rows


def wizzy_allocation_rows(text, selected, backend):
    rows = [json.loads(line) for line in text.splitlines()]
    if len(rows) != 2 or any(not isinstance(row, dict) for row in rows) or [x.get("phase") for x in rows] != ["fresh-process", "after-one-prior-wrapper"]:
        raise ValueError("missing fresh/warmed Wizzy observation")
    counters = {"allocations", "system_allocations", "reuses", "retains", "releases", "logical_frees",
                "system_frees", "cow_clones", "immortal_allocations", "immortal_hits", "live", "peak_live",
                "pooled", "peak_pooled", "deferred", "peak_deferred", "deferred_enqueued", "deferred_drained",
                "deferred_turns", "max_deferred_batch", "unbudgeted_drained"}
    transitions = {"call_exits", "spawn_exits", "vm_fallbacks", "region_starts", "closure_starts", "exports",
                   "yields", "tree_copies", "tree_copied_fields", "tree_arena_resets", "tree_reclaimed_fields"}
    for row in rows:
        strict(row, {"tag", "schema", "backend", "phase", "boundary", "success", "failure", "stdout", "stderr",
                     "counters", "body_admission", "transitions"}, "Wizzy allocation row")
        if row["tag"] != "WZAUDIT" or type(row["schema"]) is not int or row["schema"] != 1 or row["backend"] != backend:
            raise ValueError("wrong Wizzy observer identity")
        if row["success"] is not True or row["failure"] is not None or row["stderr"]:
            raise ValueError("Wizzy observer returned failed guest outcome")
        if not isinstance(row["boundary"], str) or "input construction" not in row["boundary"]:
            raise ValueError("Wizzy wrapper boundary absent")
        for key, expected in (("counters", counters), ("transitions", transitions)):
            strict(row[key], expected, f"Wizzy {key}")
            if any(type(value) is not int or value < 0 for value in row[key].values()):
                raise ValueError("Wizzy counters must be nonnegative integers")
        for live, peak in (("live", "peak_live"), ("pooled", "peak_pooled"), ("deferred", "peak_deferred")):
            if row["counters"][live] > row["counters"][peak]:
                raise ValueError("Wizzy peak below retained state")
        if not isinstance(row["body_admission"], list) or not row["body_admission"]:
            raise ValueError("native admission inventory absent")
        body_ids = set()
        for body in row["body_admission"]:
            strict(body, {"body", "name", "complete_native_support"}, "body admission")
            if type(body["body"]) is not int or body["body"] < 0 or body["body"] in body_ids or not isinstance(body["name"], str):
                raise ValueError("invalid or duplicate body admission")
            body_ids.add(body["body"])
            support = body["complete_native_support"]
            if backend == "vm" and support is not None or backend == "native" and type(support) is not bool:
                raise ValueError("wrong body admission evidence class")
        if backend == "vm" and any(row["transitions"].values()):
            raise ValueError("VM-only observation claims native transitions")
        row["assessment"] = assess(selected, row["stdout"])
        del row["stdout"]
    return rows


def measure(output, build_receipt, wzi_receipt, runs, warmups, timeout):
    if output.exists():
        raise ValueError("comparison record already exists")
    contract, selected = inventory()
    builds = load_builds(build_receipt, contract)
    wzi = json.loads(wzi_receipt.read_text(encoding="utf-8"))
    if wzi.get("source_binding") != "built-from-recorded-inputs" or not successful(wzi["build"]):
        raise ValueError("Wizzy compiler needs a successful retained source-bound build")
    if wzi["compiler_inputs"] != compiler_identity() or sha256(wzi["binary"]["path"]) != wzi["binary"]["sha256"]:
        raise ValueError("Wizzy compiler/source identity changed")
    folder = output.with_suffix(".artifacts")
    folder.mkdir(parents=True, exist_ok=False)
    by_name = {x["name"]: x for x in builds["builds"]}
    sources = check_drivers(contract)
    inputs = input_bindings()
    record = {"tag": "WZAUDIT", "schema": 1, "stamp": stamp(), "complete": False,
              "denominator": contract["denominator"], "selected_count": len(IDS),
              "source_bindings": sources, "input_bindings": inputs,
              "build_receipt": {"path": str(build_receipt), "sha256": sha256(build_receipt)},
              "wzi_receipt": {"path": str(wzi_receipt), "sha256": sha256(wzi_receipt)},
              "platform": platform.platform(), "runs": runs, "warmups": warmups, "timeout": timeout,
              "performance_boundary": "whole process: startup, input construction, frontend where applicable, solver, output formatting and IO; contended development observations",
              "records": []}
    write_json(output, record)
    for problem in contract["problems"]:
        number = problem["id"]
        chosen = [x for x in selected if x["problem"] == number]
        path = folder / (problem["directory"] + ".inputs.txt")
        path.write_bytes(encode_cases(chosen).encode("utf-8"))
        source = ARRAYS / problem["directory"]
        commands = {"wizzy": [wzi["binary"]["path"], "run", source / "main.wzi", "--", path],
                    "python": [builds["tools"]["python"]["path"], source / "main.py", path],
                    "go": [by_name[f"{number}-go"]["binary"], path],
                    "rust": [by_name[f"{number}-rust-timing"]["binary"], path]}
        entry = {"problem": number, "input": {"path": str(path), "sha256": sha256(path)},
                 "cases": [{"name": x["name"], "domain": x["domain"], "n": len(x["numbers"]),
                            "parameter": x["parameter"]} for x in chosen],
                 "correctness": [], "samples": [], "allocations": [], "outcome": "incomplete"}
        record["records"].append(entry)
        for language, command in [*commands.items(), ("wizzy-tree", [wzi["binary"]["path"], "run", source / "main.wzi", "--tree-walk", "--", path])]:
            result = run(command, timeout)
            assessment = None
            error = None
            try:
                if not successful(result):
                    raise ValueError("execution failed")
                assessment = assess(chosen, result["stdout"])
            except ValueError as failure:
                error = str(failure)
            entry["correctness"].append({"language": language, "assessment": assessment, "error": error,
                                          "process": retain_process(result, folder, f"{number}-{language}-correctness")})
            write_json(output, record)
            if error:
                entry["outcome"] = "correctness-failed"
                write_json(output, record)
                raise ValueError(f"LC{number} {language}: {error}; retained {output}")
        for index in range(warmups + runs):
            names = list(commands)
            names = names[index % len(names):] + names[:index % len(names)]
            for language in names:
                result = run(commands[language], timeout)
                error = None
                try:
                    if not successful(result):
                        raise ValueError("sample execution failed")
                    assessment = assess(chosen, result["stdout"])
                except ValueError as failure:
                    error = str(failure)
                    assessment = None
                entry["samples"].append({"language": language, "iteration": index, "warmup": index < warmups,
                                          "assessment": assessment, "error": error,
                                          "process": retain_process(result, folder, f"{number}-{language}-sample-{index}")})
                write_json(output, record)
                if error:
                    entry["outcome"] = "sample-failed"
                    write_json(output, record)
                    raise ValueError(f"LC{number} {language}: {error}; retained {output}")
        for language in ("python", "go", "rust", "wizzy-vm", "wizzy-native"):
            if language.startswith("wizzy-"):
                command = [by_name["wizzy-observe"]["binary"], source / "main.wzi", path, language.removeprefix("wizzy-")]
            elif language == "rust":
                command = [by_name[f"{number}-rust-observe"]["binary"], path, "--observe"]
            else:
                command = [*commands[language], "--observe"]
            result = run(command, timeout)
            error = None
            metrics = None
            try:
                if not successful(result):
                    raise ValueError("instrumented execution failed")
                if language.startswith("wizzy-"):
                    metrics = wizzy_allocation_rows(result["stdout"], chosen, language.removeprefix("wizzy-"))
                else:
                    assess(chosen, result["stdout"])
                    metrics = allocation_rows(language, result["stderr"], len(chosen))
                entry["allocations"].append({"language": language, "metrics": metrics,
                                             "process": retain_process(result, folder, f"{number}-{language}-allocations"), "error": None})
            except (ValueError, KeyError, TypeError) as failure:
                error = str(failure)
                entry["allocations"].append({"language": language, "metrics": None, "error": error,
                                             "process": retain_process(result, folder, f"{number}-{language}-allocations")})
            write_json(output, record)
            if error:
                entry["outcome"] = "allocation-failed"
                write_json(output, record)
                raise ValueError(f"LC{number} {language}: {error}; retained {output}")
        entry["process_seconds"] = {language: {
            "samples": [x["process"]["seconds"] for x in entry["samples"] if x["language"] == language and not x["warmup"]],
            "median": statistics.median(x["process"]["seconds"] for x in entry["samples"] if x["language"] == language and not x["warmup"]),
        } for language in commands}
        entry["outcome"] = "pass-original-and-explicit-extensions"
        write_json(output, record)
        print(f"LC{number}: checked {len(chosen)} cases across four languages and independent tree path", flush=True)
    record["complete"] = True
    record["source_stable"] = sources == check_drivers(contract) and inputs == input_bindings()
    record["tools_stable"] = stable_tools(builds["tools"]) and sha256(wzi["binary"]["path"]) == wzi["binary"]["sha256"]
    record["compiler_inputs_stable"] = wzi["compiler_inputs"] == compiler_identity()
    record["binaries_stable"] = all(sha256(row["binary"]) == row["binary_sha256"] for row in builds["builds"])
    record["materialized_inputs_stable"] = all(sha256(row["input"]["path"]) == row["input"]["sha256"] for row in record["records"])
    write_json(output, record)
    if not all(record[name] for name in ("source_stable", "tools_stable", "compiler_inputs_stable", "binaries_stable", "materialized_inputs_stable")):
        raise ValueError("comparison inputs changed")
    return record


def main(argv=None):
    supplied = {arg.split("=", 1)[0] for arg in (sys.argv[1:] if argv is None else argv) if arg.startswith("--")}
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--inventory", action="store_true")
    parser.add_argument("--build-drivers", action="store_true")
    parser.add_argument("--run", action="store_true")
    parser.add_argument("--output", type=Path)
    parser.add_argument("--build-receipt", type=Path)
    parser.add_argument("--resume-builds", type=Path)
    parser.add_argument("--wzi-receipt", type=Path)
    parser.add_argument("--runs", type=int, default=3)
    parser.add_argument("--warmups", type=int, default=1)
    parser.add_argument("--timeout", type=float, default=1800)
    args = parser.parse_args(argv)
    if sum((args.inventory, args.build_drivers, args.run)) != 1:
        parser.error("select exactly one operation")
    if not math.isfinite(args.timeout) or args.timeout <= 0 or args.runs < 2 or args.warmups < 0:
        parser.error("timeout must be finite and positive, runs at least two, warmups nonnegative")
    if args.inventory:
        if supplied - {"--inventory"}:
            parser.error("inventory does not consume result or build paths")
    elif not args.output:
        parser.error("operation requires --output")
    if args.build_drivers:
        if supplied & {"--build-receipt", "--wzi-receipt", "--runs", "--warmups"}:
            parser.error("build operation does not consume receipts")
        build_drivers(args.output, args.timeout, args.resume_builds)
        return 0
    if args.run:
        if args.resume_builds:
            parser.error("run does not consume build continuation")
        if not args.build_receipt or not args.wzi_receipt:
            parser.error("run requires --build-receipt and --wzi-receipt")
        measure(args.output, args.build_receipt, args.wzi_receipt, args.runs, args.warmups, args.timeout)
        return 0
    contract, selected = inventory()
    print(json.dumps({"denominator": contract["denominator"], "selected": len(contract["problems"]),
                      "cases": {problem: sum(x["problem"] == problem for x in selected) for problem in IDS}}, indent=2))
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (ValueError, OSError, json.JSONDecodeError) as error:
        print(f"error: {error}", file=sys.stderr)
        sys.exit(1)
