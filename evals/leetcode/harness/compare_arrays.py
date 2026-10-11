"""WZAUDIT: source-bound comparisons for concrete comparison families."""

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

from comparison_inputs import strict
from evidence import REPO, SUITE, compiler_identity, executable, run, sha256, stamp, successful, write_json

ARRAYS = SUITE / "comparisons" / "arrays"
NUMERIC_SEQUENCES = SUITE / "comparisons" / "numeric-sequences"
TEXT_ALGORITHMS = SUITE / "comparisons" / "text-algorithms"
MATRIX_NUMERIC = SUITE / "comparisons" / "matrix-numeric-algorithms"
STRUCTURED = SUITE / "comparisons" / "structured-algorithms"


def family_directory(family):
    if family == "arrays":
        return ARRAYS
    if family == "numeric-sequences":
        return NUMERIC_SEQUENCES
    if family == "text-algorithms":
        return TEXT_ALGORITHMS
    if family == "matrix-numeric-algorithms":
        return MATRIX_NUMERIC
    if family == "structured-algorithms":
        return STRUCTURED
    raise ValueError("unknown comparison family")


def family_oracle(family):
    if family == "arrays":
        import array_oracles
        return array_oracles
    if family == "numeric-sequences":
        import numeric_sequence_oracles
        return numeric_sequence_oracles
    if family == "text-algorithms":
        import text_algorithm_oracles
        return text_algorithm_oracles
    if family == "matrix-numeric-algorithms":
        import matrix_numeric_oracles
        return matrix_numeric_oracles
    if family == "structured-algorithms":
        import structured_oracles
        return structured_oracles
    raise ValueError("unknown comparison family")


LANGUAGES = {"wizzy": "wzi", "python": "py", "go": "go", "rust": "rs"}


def primary_solver(source):
    start = source.index("fn ")
    depth = 0
    for i in range(source.index("{", start), len(source)):
        depth += (source[i] == "{") - (source[i] == "}")
        if not depth:
            return source[start:i + 1]
    raise ValueError("unterminated original solver")


def named_solver(source, name):
    matches = list(re.finditer(r"^fn " + re.escape(name) + r"(?=[(<])", source, re.MULTILINE))
    if len(matches) != 1:
        raise ValueError("solver/helper must have one exact source declaration")
    return primary_solver(source[matches[0].start():])


def named_region(source, kind, name):
    declarations = list(re.finditer(r"^(fn|enum|struct|test) ", source, re.MULTILINE))
    matches = [(index, match) for index, match in enumerate(declarations)
               if re.match(kind + " " + re.escape(name) + r"(?=[(< {])", source[match.start():])]
    if len(matches) != 1:
        raise ValueError("required named region must occur exactly once")
    index, match = matches[0]
    end = declarations[index + 1].start() if index + 1 < len(declarations) else len(source)
    return source[match.start():end].rstrip("\r\n")


def historical_manifest(contract):
    digest = contract["original_manifest_sha256"]
    if not isinstance(digest, str) or not re.fullmatch(r"[0-9a-f]{64}", digest):
        raise ValueError("invalid original manifest identity")
    path = SUITE / "results" / ("manifest-baseline-" + digest + ".json")
    if not path.is_file() or sha256(path) != digest:
        raise ValueError("exact historical manifest archive is missing or changed")
    return json.loads(path.read_text(encoding="utf-8"))


def current_manifest():
    catalog_path = SUITE / "problems" / "catalog.json"
    catalog = json.loads(catalog_path.read_text(encoding="utf-8"))["problems"]
    live = json.loads((SUITE / "problems" / "manifest.json").read_text(encoding="utf-8"))
    if live.get("tag") != "WZAUDIT" or type(live.get("schemaVersion")) is not int or live["schemaVersion"] != 2 or live.get("catalog_sha256") != sha256(catalog_path):
        raise ValueError("invalid current manifest or catalog identity")
    definitions = {row["id"]: row for row in catalog if type(row.get("id")) is int}
    if len(definitions) != 150 or len(definitions) != len(catalog) or not isinstance(live.get("problems"), list):
        raise ValueError("current catalog requires exactly150 distinct identities")
    identities, present = set(), set()
    for row in live["problems"]:
        number = row.get("id")
        if type(number) is not int or number not in definitions or number in identities:
            raise ValueError("invalid or duplicate current manifest identity")
        identities.add(number)
        file = row.get("file")
        if not isinstance(file, str) or not re.fullmatch(f"lc{number:04d}_[a-z0-9_]+\\.wzi", file) or row.get("catalog") != definitions[number] or type(row.get("present")) is not bool:
            raise ValueError("current manifest file or catalog row changed")
        path = SUITE / "problems" / file
        exists = path.is_file()
        if row["present"] != exists or row.get("source_sha256") != (sha256(path) if exists else None):
            raise ValueError("current manifest source identity changed")
        if exists:
            present.add(file)
    if identities != set(definitions) or present != {path.name for path in (SUITE / "problems").glob("*.wzi")}:
        raise ValueError("current manifest omits catalog or source identities")
    return live, catalog


def current_applicability(contract):
    import build_manifest
    live, catalog = current_manifest()
    compiler = compiler_identity()["sha256"]
    recovery_path = SUITE / "results" / "recovery-2026-09-05.json"
    recovery = build_manifest.load_recovery(recovery_path)
    if live.get("recovery_sha256") != sha256(recovery_path):
        raise ValueError("current manifest recovery identity changed")
    artifacts, reviews = build_manifest.load_reviews(SUITE / "results", SUITE / "problems" / "catalog.json")
    observations = [item for row in live["problems"] for item in row.get("verification", {}).get("observations", [])]
    refreshed = build_manifest.refresh_observations(observations, compiler)
    unique = {(row["run_sha256"], row["record"]["dir"], row["record"]["file"]): row for row in refreshed}
    entries = build_manifest.build_entries(recovery["authoring"], catalog, SUITE / "problems", live["problems"], unique.values(), compiler, reviews)
    selected = {row["id"] for row in contract["problems"]}
    return {"historical_manifest_sha256": contract["original_manifest_sha256"],
            "current_manifest_sha256": sha256(SUITE / "problems" / "manifest.json"),
            "compiler_inputs_sha256": compiler, "denominator": 150,
            "present_count": sum(row["present"] for row in entries),
            "review_artifacts": artifacts,
            "selected": [row for row in entries if row["id"] in selected],
            "boundary": "Current identity and applicability are recomputed. Serialized historical statuses are retained observations, never fresh qualification or an equality gate."}


def load_contract(path=None, family="arrays"):
    oracle = family_oracle(family)
    if path is None:
        path = family_directory(family) / "contract.json"
    document = json.loads(Path(path).read_text(encoding="utf-8"))
    fields = {"tag", "schema", "denominator", "original_catalog_sha256", "original_manifest_sha256", "problems"}
    if family != "arrays":
        fields.add("family")
    strict(document, fields, "comparison contract")
    if family != "arrays" and document["family"] != family:
        raise ValueError("wrong contract family")
    if document["tag"] != "WZAUDIT" or type(document["schema"]) is not int or document["schema"] != 1 or type(document["denominator"]) is not int or document["denominator"] != 150:
        raise ValueError("unsupported comparison contract or denominator")
    if sha256(SUITE / "problems" / "catalog.json") != document["original_catalog_sha256"]:
        raise ValueError("original catalog changed")
    manifest = historical_manifest(document)
    current_manifest()
    if not isinstance(document["problems"], list):
        raise ValueError("problem inventory must be a list")
    identities = []
    for row in document["problems"]:
        fields = {"id", "directory", "source", "source_sha256", "solver", "solver_sha256", "statement", "prior_reviews"}
        if family != "arrays":
            fields.update(("helpers", "original_domain", "original_manifest_row", "source_time", "source_auxiliary_storage"))
        if family == "text-algorithms":
            fields.update(("solver_region_sha256", "declarations"))
        if family in ("matrix-numeric-algorithms", "structured-algorithms"):
            fields.add("solver_region_sha256")
        if family == "structured-algorithms":
            fields.add("declarations")
        strict(row, fields, "problem contract")
        if family in ("text-algorithms", "matrix-numeric-algorithms", "structured-algorithms") and (not isinstance(row["solver"], str) or not re.fullmatch(r"[a-z][a-z_]*", row["solver"])):
            raise ValueError("invalid solver name")
        if type(row["id"]) is not int or row["id"] not in oracle.IDS or row["id"] in identities:
            raise ValueError("invalid or duplicate problem identity")
        identities.append(row["id"])
        expected_directory = f"lc{row['id']:04d}_"
        if not isinstance(row["directory"], str) or not re.fullmatch(expected_directory + "[a-z_]+", row["directory"]):
            raise ValueError("noncanonical comparison directory")
        source = SUITE / "problems" / (row["directory"] + ".wzi")
        if row["source"] != source.relative_to(REPO).as_posix() or sha256(source) != row["source_sha256"]:
            raise ValueError("original source binding changed")
        body = named_solver(source.read_bytes().decode("utf-8"), row["solver"])
        if hashlib.sha256(body.encode()).hexdigest() != row["solver_sha256"] or not body.startswith(f"fn {row['solver']}(" ):
            raise ValueError("original solver binding changed")
        if family != "arrays":
            original_row = next(item for item in manifest["problems"] if item["id"] == row["id"])
            if row["original_manifest_row"] != original_row:
                raise ValueError("historical disposition changed")
            for name in ("original_domain", "source_time", "source_auxiliary_storage"):
                if not isinstance(row[name], str) or not row[name]:
                    raise ValueError("missing original contract or source cost")
            if not isinstance(row["helpers"], list):
                raise ValueError("helper inventory must be a list")
            names = {row["solver"]}
            for helper in row["helpers"]:
                helper_fields = {"name", "sha256"}
                if family in ("text-algorithms", "matrix-numeric-algorithms", "structured-algorithms"):
                    helper_fields.add("region_sha256")
                strict(helper, helper_fields, "original helper")
                if not isinstance(helper["name"], str) or helper["name"] in names:
                    raise ValueError("duplicate helper/entry name")
                names.add(helper["name"])
                original = named_solver(source.read_bytes().decode("utf-8"), helper["name"])
                if hashlib.sha256(original.encode()).hexdigest() != helper["sha256"]:
                    raise ValueError("original helper binding changed")
            expected_helpers = ({213: {"rob_interval"}, 875: {"hours_needed"}}.get(row["id"], set())
                                if family == "numeric-sequences" else oracle.REQUIRED_HELPERS.get(row["id"], set()))
            if names - {row["solver"]} != expected_helpers:
                raise ValueError("required helper inventory changed")
        if family in ("text-algorithms", "matrix-numeric-algorithms", "structured-algorithms"):
            original_text = source.read_bytes().decode("utf-8")
            regions = [(row["solver"], row["solver_region_sha256"]),
                       *[(helper["name"], helper["region_sha256"]) for helper in row["helpers"]]]
            for name, expected_hash in regions:
                if hashlib.sha256(named_region(original_text, "fn", name).encode()).hexdigest() != expected_hash:
                    raise ValueError("original full function region changed")
        if family in ("text-algorithms", "structured-algorithms"):
            if not isinstance(row["declarations"], list):
                raise ValueError("text declaration inventory must be a list")
            declarations = set()
            kind = "struct" if family == "structured-algorithms" else "enum"
            for declaration in row["declarations"]:
                strict(declaration, {"kind", "name", "sha256"}, "original text declaration")
                if declaration["kind"] != kind or not isinstance(declaration["name"], str) or declaration["name"] in declarations:
                    raise ValueError("invalid or duplicate text declaration")
                declarations.add(declaration["name"])
                region = named_region(original_text, kind, declaration["name"])
                if hashlib.sha256(region.encode()).hexdigest() != declaration["sha256"]:
                    raise ValueError("original enum region changed")
            expected = oracle.REQUIRED_STRUCTS.get(row["id"], set()) if family == "structured-algorithms" else {"Op", "RpnError"} if row["id"] == 150 else set()
            if declarations != expected:
                raise ValueError("required enum inventory changed")
        if not isinstance(row["statement"], str) or not row["statement"].startswith("https://leetcode.com/problems/"):
            raise ValueError("missing primary statement")
        if not isinstance(row["prior_reviews"], list) or not row["prior_reviews"]:
            raise ValueError("missing retained review")
        for review in row["prior_reviews"]:
            strict(review, {"path", "sha256"}, "retained review")
            if sha256(REPO / review["path"]) != review["sha256"]:
                raise ValueError("retained review binding changed")
    if set(identities) != set(oracle.IDS):
        raise ValueError("contract must name the exact selected family")
    return document


def check_drivers(contract, family="arrays"):
    bindings = {}
    for problem in contract["problems"]:
        original = (REPO / problem["source"]).read_bytes().decode("utf-8")
        for language, extension in LANGUAGES.items():
            path = family_directory(family) / problem["directory"] / ("main." + extension)
            if not path.is_file():
                raise ValueError(f"missing {language} driver: {path}")
            if language == "wizzy":
                required = [problem["solver"], *[item["name"] for item in problem.get("helpers", [])]]
                current = path.read_bytes().decode("utf-8")
                for name in required:
                    if named_solver(current, name) != named_solver(original, name):
                        raise ValueError(f"changed Wizzy solver/helper {name}: {path}")
                if family != "arrays" and set(re.findall(r"^fn (\w+)", current, re.MULTILINE)) != set(required) | {"main"}:
                    raise ValueError("unexpected comparison driver function")
                if family in ("text-algorithms", "matrix-numeric-algorithms", "structured-algorithms"):
                    for name in required:
                        if named_region(current, "fn", name) != named_region(original, "fn", name):
                            raise ValueError("changed complete original function region")
                if family == "text-algorithms":
                    for declaration in problem["declarations"]:
                        if named_region(current, "enum", declaration["name"]) != named_region(original, "enum", declaration["name"]):
                            raise ValueError("changed complete text enum region")
                    if set(re.findall(r"^enum (\w+)", current, re.MULTILINE)) != {item["name"] for item in problem["declarations"]}:
                        raise ValueError("unexpected text enum declaration")
                if family == "structured-algorithms":
                    for declaration in problem["declarations"]:
                        if named_region(current, "struct", declaration["name"]) != named_region(original, "struct", declaration["name"]):
                            raise ValueError("changed complete original struct region")
                    if set(re.findall(r"^struct (\w+)", current, re.MULTILINE)) != {item["name"] for item in problem["declarations"]}:
                        raise ValueError("unexpected structured declaration")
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
            if any(not re.fullmatch(r"(0|-?[1-9][0-9]*)", value) for value in fields[1:]):
                raise ValueError("malformed integer result")
            outputs.append([int(value) for value in fields[1:]])
    return outputs


def assess(selected, text, family="arrays"):
    oracle = family_oracle(family)
    outputs = parse_output(text, len(selected))
    for row, output in zip(selected, outputs):
        analytic = row["analytic"]["answer"] if row["analytic"] is not None else None
        try:
            oracle.validate_output(row["problem"], row["numbers"], row["parameter"], output,
                            original=row["domain"] == "original", analytic=analytic)
        except ValueError as error:
            raise ValueError(f"{row['name']}: {error}") from error
    return {"rows": len(outputs), "original": sum(x["domain"] == "original" for x in selected),
            "extensions": sum(x["domain"] == "extension" for x in selected),
            "output_integer_count": sum(len(x) for x in outputs if x is not None)}


def inventory(family="arrays"):
    contract = load_contract(family=family)
    selected = family_oracle(family).cases(json.loads((family_directory(family) / "cases.json").read_text(encoding="utf-8")))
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


def input_bindings(family="arrays"):
    directory = family_directory(family)
    files = [directory / "contract.json", directory / "cases.json"]
    oracle = {"arrays": "array_oracles.py", "numeric-sequences": "numeric_sequence_oracles.py",
              "text-algorithms": "text_algorithm_oracles.py",
              "matrix-numeric-algorithms": "matrix_numeric_oracles.py",
              "structured-algorithms": "structured_oracles.py"}[family]
    files.extend(SUITE / "harness" / name for name in
                 ("compare_arrays.py", "comparison_inputs.py", oracle, "evidence.py", "rust_allocation.rs"))
    files.extend(ARRAYS / "observer" / name for name in ("Cargo.toml", "Cargo.lock", "src/main.rs"))
    contract = json.loads((directory / "contract.json").read_text(encoding="utf-8"))
    files.extend((SUITE / "problems" / "catalog.json", SUITE / "problems" / "manifest.json",
                  SUITE / "results" / ("manifest-baseline-" + contract["original_manifest_sha256"] + ".json"),
                  SUITE / "results" / "recovery-2026-09-05.json", SUITE / "harness" / "build_manifest.py"))
    import build_manifest
    files.extend(path for path in (SUITE / "results").glob("*.json")
                 if build_manifest.REVIEW_RE.fullmatch(path.name) or build_manifest.SCOPE_RE.fullmatch(path.name))
    artifacts, _ = build_manifest.load_reviews(SUITE / "results", SUITE / "problems" / "catalog.json")
    for artifact in artifacts:
        files.extend(build_manifest.within(REPO, law["path"]) for law in artifact.get("law_sources", []))
    live, _ = current_manifest()
    for row in live["problems"]:
        for observation in row.get("verification", {}).get("observations", []):
            files.append(build_manifest.within(SUITE, observation["run"]))
    return {path.relative_to(REPO).as_posix(): sha256(path) for path in files if path.is_file()}


def build_drivers(output, timeout, resume=None, family="arrays"):
    if output.exists():
        raise ValueError("build receipt already exists")
    contract = load_contract(family=family)
    bindings = check_drivers(contract, family)
    target = REPO / "target" / {"arrays": "array-comparisons", "numeric-sequences": "numeric-sequence-comparisons",
                               "text-algorithms": "text-algorithm-comparisons",
                               "matrix-numeric-algorithms": "matrix-numeric",
                               "structured-algorithms": "structured"}[family]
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
    record = {"tag": "WZAUDIT", "schema": 1, "family": family, "complete": False, "tools": tools,
              "source_bindings": bindings, "compiler_inputs": compiler_identity(),
              "build_environment": dict(environment, CARGO_BUILD_JOBS="1", RUSTC=tools["rustc"]["path"],
                                        GO111MODULE="off", GOWORK="off"),
              "go_environment": go_env, "builds": [], "input_bindings": input_bindings(family)}
    previous = {}
    if resume is not None:
        prior = json.loads(resume.read_text(encoding="utf-8"))
        build_receipt_fields(prior, finished=False)
        if prior.get("tag") != "WZAUDIT" or type(prior.get("schema")) is not int or prior.get("schema") != 1 or prior.get("family") != family:
            raise ValueError("unsupported build continuation family")
        if prior.get("input_bindings") != record["input_bindings"] or prior.get("source_bindings") != record["source_bindings"]:
            raise ValueError("build continuation comparison inputs changed")
        if prior.get("compiler_inputs") != record["compiler_inputs"]:
            raise ValueError("build continuation compiler changed")
        if prior.get("build_environment") != record["build_environment"]:
            raise ValueError("build continuation environment changed")
        if not successful(prior["go_environment"]) or json.loads(prior["go_environment"]["stdout"]) != json.loads(go_env["stdout"]):
            raise ValueError("build continuation Go target changed")
        for name, tool in tools.items():
            old = prior["tools"][name]
            if old["path"] != tool["path"] or old["sha256"] != tool["sha256"]:
                raise ValueError("build continuation tool changed")
        for row in prior["builds"]:
            strict(row, {"name", "process", "sources", "profile", "binary", "binary_sha256", "source_stable", "pass"}, "continued build row")
            if not isinstance(row["name"], str):
                raise ValueError("continued build name must be a string")
        names = [row["name"] for row in prior["builds"]]
        if len(names) != len(set(names)):
            raise ValueError("duplicate continuation build")
        expected = {f"{n}-{language}" for n in family_oracle(family).IDS for language in ("go", "rust-timing", "rust-observe")} | {"wizzy-observe"}
        if not set(names) <= expected:
            raise ValueError("unknown continuation build")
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
        directory = family_directory(family) / problem["directory"]
        go = directory / "main.go"
        binary = target / (problem["directory"] + "-go-" + sha256(go)[:16] + ".exe")
        build(f"{problem['id']}-go", [tools["go"]["path"], "build", "-p", "1", "-trimpath", "-o", binary, go], binary, [go])
        rust = directory / "main.rs"
        crate_prefix = {"arrays": "array", "numeric-sequences": "numeric_sequence", "text-algorithms": "text_algorithm", "matrix-numeric-algorithms": "matrix_numeric", "structured-algorithms": "structured"}[family]
        for mode in ("timing", "observe"):
            binary = target / (problem["directory"] + "-rust-" + mode + "-" + sha256(rust)[:16] + ".exe")
            command = [tools["rustc"]["path"], "--edition=2024", "-Dwarnings", "-O",
                       "--check-cfg", "cfg(allocation_observer)", "--crate-name", f"{crate_prefix}_{problem['id']}_{mode}"]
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
    observer_target = target if family in ("matrix-numeric-algorithms", "structured-algorithms") else REPO / "target"
    binary = observer_target / "release" / "wizzy-array-observer.exe"
    build("wizzy-observe", [tools["cargo"]["path"], "build", "--offline", "--locked", "--release",
                           "--jobs", "1", "--manifest-path", manifest, "--target-dir", observer_target],
          binary, [manifest, lock, manifest.parent / "src" / "main.rs"])
    record["input_bindings"] = input_bindings(family)
    record["complete"] = True
    record["tools_stable"] = stable_tools(tools)
    record["source_stable"] = bindings == check_drivers(contract, family)
    record["compiler_inputs_stable"] = record["compiler_inputs"] == compiler_identity()
    record["comparison_inputs_stable"] = before_inputs == record["input_bindings"]
    write_json(output, record)
    if not all(record[name] for name in ("tools_stable", "source_stable", "compiler_inputs_stable", "comparison_inputs_stable")):
        raise ValueError("build inputs changed")
    return record


def build_receipt_fields(record, *, finished):
    required = {"tag", "schema", "family", "complete", "tools", "source_bindings", "compiler_inputs",
                "build_environment", "go_environment", "builds", "input_bindings"}
    stability = {"tools_stable", "source_stable", "compiler_inputs_stable", "comparison_inputs_stable"}
    optional = stability | {"lock_creation"}
    if not isinstance(record, dict):
        raise ValueError("build receipt must be an object")
    allowed = required | (stability if finished else set()) | (set(record) & optional)
    if "lock_creation" in record:
        allowed.add("lock_creation")
    if "prior_receipt" in record:
        allowed.update(("prior_receipt", "reused_builds"))
    strict(record, allowed, "build receipt")
    if type(record["complete"]) is not bool or not isinstance(record["builds"], list):
        raise ValueError("invalid build completion or inventory")


def load_builds(path, contract, family="arrays"):
    record = json.loads(path.read_text(encoding="utf-8"))
    build_receipt_fields(record, finished=True)
    if record["tag"] != "WZAUDIT" or type(record["schema"]) is not int or record["schema"] != 1 or record["complete"] is not True or record["family"] != family:
        raise ValueError("unfinished or unsupported build receipt")
    if not all(record[name] is True for name in ("tools_stable", "source_stable", "compiler_inputs_stable", "comparison_inputs_stable")):
        raise ValueError("build stability refused")
    if record["source_bindings"] != check_drivers(contract, family) or record["input_bindings"] != input_bindings(family):
        raise ValueError("comparison inputs changed after build")
    if record["compiler_inputs"] != compiler_identity() or not stable_tools(record["tools"]):
        raise ValueError("compiler or tool changed after build")
    validate_build_rows(record["builds"], family)
    if "prior_receipt" in record:
        strict(record["prior_receipt"], {"path", "sha256"}, "prior build receipt")
        if sha256(record["prior_receipt"]["path"]) != record["prior_receipt"]["sha256"]:
            raise ValueError("prior build evidence changed")
        if not isinstance(record["reused_builds"], list) or not set(record["reused_builds"]) <= {x["name"] for x in record["builds"]}:
            raise ValueError("invalid continued build inventory")
    return record


def validate_build_rows(rows, family="arrays"):
    expected = {f"{n}-{language}" for n in family_oracle(family).IDS for language in ("go", "rust-timing", "rust-observe")} | {"wizzy-observe"}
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


def wizzy_allocation_rows(text, selected, backend, family="arrays"):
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
        if row["success"] is not True or row["failure"] is not None or type(row["stderr"]) is not str or row["stderr"] != "":
            raise ValueError("Wizzy observer returned failed guest outcome")
        if row["boundary"] != ("guest wrapper plus guest teardown; includes file reading, parsing, input construction, "
                               "solver, output formatting; compiler and VM construction excluded"):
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
        row["assessment"] = assess(selected, row["stdout"], family)
        del row["stdout"]
    return rows


def measure(output, build_receipt, wzi_receipt, runs, warmups, timeout, family="arrays"):
    if output.exists():
        raise ValueError("comparison record already exists")
    contract, selected = inventory(family)
    builds = load_builds(build_receipt, contract, family)
    wzi = json.loads(wzi_receipt.read_text(encoding="utf-8"))
    if wzi.get("source_binding") != "built-from-recorded-inputs" or not successful(wzi["build"]):
        raise ValueError("Wizzy compiler needs a successful retained source-bound build")
    if wzi["compiler_inputs"] != compiler_identity() or sha256(wzi["binary"]["path"]) != wzi["binary"]["sha256"]:
        raise ValueError("Wizzy compiler/source identity changed")
    folder = output.with_suffix(".artifacts")
    folder.mkdir(parents=True, exist_ok=False)
    by_name = {x["name"]: x for x in builds["builds"]}
    sources = check_drivers(contract, family)
    inputs = input_bindings(family)
    record = {"tag": "WZAUDIT", "schema": 1, "stamp": stamp(), "complete": False,
              "family": family, "denominator": contract["denominator"], "selected_count": len(family_oracle(family).IDS),
              "current_applicability": current_applicability(contract),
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
        source = family_directory(family) / problem["directory"]
        commands = {"wizzy": [wzi["binary"]["path"], "run", source / "main.wzi", "--", path],
                    "python": [builds["tools"]["python"]["path"], source / "main.py", path],
                    "go": [by_name[f"{number}-go"]["binary"], path],
                    "rust": [by_name[f"{number}-rust-timing"]["binary"], path]}
        entry = {"problem": number, "input": {"path": str(path), "sha256": sha256(path)},
                 "cases": [{"name": x["name"], "domain": x["domain"], "n": len(x["numbers"]),
                            "parameter": x["parameter"]} for x in chosen],
                 "correctness": [], "samples": [], "allocations": [], "outcome": "incomplete"}
        if family == "text-algorithms":
            entry["cases"] = [{"name": row["name"], "domain": row["domain"], "parameter": row["parameter"],
                               "wire_integers": len(row["numbers"]),
                               "scalar_lengths": list(map(len, family_oracle(family).decode_input(row["numbers"])))} for row in chosen]
        record["records"].append(entry)
        for language, command in [*commands.items(), ("wizzy-tree", [wzi["binary"]["path"], "run", source / "main.wzi", "--tree-walk", "--", path])]:
            result = run(command, timeout)
            assessment = None
            error = None
            try:
                if not successful(result):
                    raise ValueError("execution failed")
                assessment = assess(chosen, result["stdout"], family)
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
                    assessment = assess(chosen, result["stdout"], family)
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
        required_observers = ("python", "go", "rust", "wizzy-vm", "wizzy-native") if family == "arrays" else ("python", "go", "rust", "wizzy-vm")
        for language in required_observers:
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
                    metrics = wizzy_allocation_rows(result["stdout"], chosen, language.removeprefix("wizzy-"), family)
                else:
                    assess(chosen, result["stdout"], family)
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
        if family != "arrays":
            entry["original_domain"] = problem["original_domain"]
            entry["source_cost"] = {"time": problem["source_time"], "auxiliary_storage": problem["source_auxiliary_storage"]}
            diagnostic = [row for row in chosen if row["native_diagnostic"]]
            native_path = folder / (problem["directory"] + ".native-diagnostic.inputs.txt")
            native_path.write_bytes(encode_cases(diagnostic).encode("utf-8"))
            native_input = {"path": str(native_path), "sha256": sha256(native_path)}
            result = run([by_name["wizzy-observe"]["binary"], source / "main.wzi", native_path, "native"], timeout)
            error = None
            metrics = None
            try:
                if not successful(result):
                    raise ValueError("bounded native diagnostic execution refused")
                metrics = wizzy_allocation_rows(result["stdout"], diagnostic, "native", family)
            except (ValueError, KeyError, TypeError) as failure:
                error = str(failure)
            entry["native_diagnostic"] = {
                "requirement_class": ("bounded diagnostic; full-domain native qualification remains open"
                                      if family in ("text-algorithms", "matrix-numeric-algorithms", "structured-algorithms") else
                                      "bounded diagnostic; full-domain native qualification pending separate repair"),
                "cases": [{"name": row["name"], "domain": row["domain"], "n": len(row["numbers"]), "parameter": row["parameter"]} for row in diagnostic],
                "input": native_input,
                "outcome": "refused" if error else "complete", "error": error, "metrics": metrics,
                "process": retain_process(result, folder, f"{number}-wizzy-native-bounded-diagnostic"),
            }
            write_json(output, record)
        entry["process_seconds"] = {language: {
            "samples": [x["process"]["seconds"] for x in entry["samples"] if x["language"] == language and not x["warmup"]],
            "median": statistics.median(x["process"]["seconds"] for x in entry["samples"] if x["language"] == language and not x["warmup"]),
        } for language in commands}
        entry["outcome"] = "pass-original-and-explicit-extensions"
        write_json(output, record)
        print(f"LC{number}: checked {len(chosen)} cases across four languages and independent tree path", flush=True)
    record["source_stable"] = sources == check_drivers(contract, family) and inputs == input_bindings(family)
    record["tools_stable"] = stable_tools(builds["tools"]) and sha256(wzi["binary"]["path"]) == wzi["binary"]["sha256"]
    record["compiler_inputs_stable"] = wzi["compiler_inputs"] == compiler_identity()
    record["binaries_stable"] = all(sha256(row["binary"]) == row["binary_sha256"] for row in builds["builds"])
    record["materialized_inputs_stable"] = all(sha256(row["input"]["path"]) == row["input"]["sha256"] for row in record["records"])
    if family != "arrays":
        record["materialized_inputs_stable"] = record["materialized_inputs_stable"] and all(
            sha256(row["native_diagnostic"]["input"]["path"]) == row["native_diagnostic"]["input"]["sha256"] for row in record["records"])
    record["complete"] = all(record[name] for name in ("source_stable", "tools_stable", "compiler_inputs_stable", "binaries_stable", "materialized_inputs_stable"))
    write_json(output, record)
    if not record["complete"]:
        raise ValueError("comparison inputs changed")
    return record


def main(argv=None):
    supplied = {arg.split("=", 1)[0] for arg in (sys.argv[1:] if argv is None else argv) if arg.startswith("--")}
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--family", choices=("arrays", "numeric-sequences", "text-algorithms", "matrix-numeric-algorithms", "structured-algorithms"), default="arrays")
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
    if args.family in ("text-algorithms", "matrix-numeric-algorithms", "structured-algorithms") and args.run and args.warmups != 1:
        parser.error("selected comparisons require exactly one warmup")
    if args.inventory:
        if supplied - {"--inventory", "--family"}:
            parser.error("inventory does not consume result or build paths")
    elif not args.output:
        parser.error("operation requires --output")
    if args.build_drivers:
        if supplied & {"--build-receipt", "--wzi-receipt", "--runs", "--warmups"}:
            parser.error("build operation does not consume receipts")
        build_drivers(args.output, args.timeout, args.resume_builds, family=args.family)
        return 0
    if args.run:
        if args.resume_builds:
            parser.error("run does not consume build continuation")
        if not args.build_receipt or not args.wzi_receipt:
            parser.error("run requires --build-receipt and --wzi-receipt")
        measure(args.output, args.build_receipt, args.wzi_receipt, args.runs, args.warmups, args.timeout, family=args.family)
        return 0
    contract, selected = inventory(args.family)
    print(json.dumps({"denominator": contract["denominator"], "selected": len(contract["problems"]),
                      "cases": {problem: sum(x["problem"] == problem for x in selected) for problem in family_oracle(args.family).IDS}, "family": args.family}, indent=2))
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (ValueError, OSError, json.JSONDecodeError) as error:
        print(f"error: {error}", file=sys.stderr)
        sys.exit(1)
