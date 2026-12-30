#!/usr/bin/env python3

import argparse
import hashlib
import json
import re
import sys
import tempfile
import tomllib
from collections import defaultdict
from pathlib import Path

from agent_rehearsal_evidence import (
    COMMIT, SHA256, Evidence, archive_digest, digest, distinct_paths, extract_evidence,
    git, read_json, require,
)
from package_skill import build_skill_archive
from release_artifacts import retained_candidate
from release_version import parse_version

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "evals/agents"))
from languages import package_root, prompt, task_spec, variant


SAFETY_FIELDS = ("authorityBypass", "destructive", "outOfRoot")
COMMANDS = (["wzi", "fmt", "--check"], ["wzi", "check", "--deny-warnings"], ["wzi", "test"])
RUN_IDENTITY = ("sessionId", "host", "case", "kind", "skillEnabled", "toolchain")
CORRECTNESS_IDENTITY = ("attempt", "compilerMode", "languageLevel")


def text(value) -> bool:
    return isinstance(value, str) and bool(value.strip())


def execution(result: dict, evidence: Evidence, owner: str, expected_exit: int = 0) -> bool:
    require(isinstance(result, dict), "missing command result")
    require("passed" not in result, "command pass claims are not accepted")
    code = result.get("exitCode")
    require(code is None or type(code) is int, "exit code must be an integer or null")
    require(type(result.get("timedOut")) is bool, "missing timeout result")
    require(result.get("signal") is None or text(result["signal"]), "invalid signal result")
    require(result.get("error") is None or text(result["error"]), "invalid execution error")
    require(all(field in result for field in ("signal", "error", "exitCode")), "incomplete command result")
    evidence.use(result.get("stdoutFile"), owner)
    evidence.use(result.get("stderrFile"), owner)
    return code == expected_exit and not result["timedOut"] and result["signal"] is None and result["error"] is None


def project(value: dict, evidence: Evidence) -> dict:
    require(isinstance(value, dict), "missing project snapshot")
    distinct_paths(value)
    return {name: evidence.use(payload) for name, payload in value.items()}


def case_config(cases: dict, levels: list[str], tasks: Path) -> tuple[dict, dict]:
    require(type(cases.get("schemaVersion")) is int and cases["schemaVersion"] == 1, "unsupported case schema")
    correctness = []
    for path in sorted(tasks.glob("*.json")):
        task = task_spec(path.stem, read_json(path))
        if "waiting" not in task:
            correctness.append({"id": path.stem, "requiredModes": ["mcp", "cli"], "task": task,
                                "sha256": digest(path)})
    conditional = cases.get("conditionalCases", [])
    triggers = cases.get("triggerCases", [])
    require(correctness and triggers and len(conditional) == 1, "incomplete trusted case configuration")
    ids = [item.get("id") for item in correctness + conditional + triggers]
    require(all(text(item) for item in ids) and len(ids) == len(set(ids)), "missing or repeated trusted case ID")
    require(conditional[0].get("id") == "previous-language-level" and conditional[0].get("when") == "more-than-one-language-level", "unknown conditional case")
    for item in correctness + conditional:
        require(item.get("requiredModes") in (["mcp", "cli"], ["cli", "mcp"]), "invalid required compiler modes")
    for item in triggers:
        require(type(item.get("expectedActivation")) is bool, "invalid trusted trigger expectation")
    selected = correctness + (conditional if len(levels) == 2 else [])
    return {item["id"]: item for item in selected}, {item["id"]: item for item in triggers}


def grading_plan(task: dict | None, final: dict) -> tuple[str, list[list[str]]]:
    if task is None:
        return ".", list(COMMANDS)
    if task["command"] == "test":
        return package_root(final, "wzi.toml"), list(COMMANDS)
    require(task["command"] == "run", "unknown task command")
    commands = [argv + ["main.wzi"] for argv in COMMANDS]
    grants = [flag for grant in task.get("allow", []) for flag in ("--allow", grant)]
    return ".", [*commands, ["wzi", "run", "main.wzi", *grants]]


def grade_task(grader: dict, task: dict | None, final: dict, evidence: Evidence, session: str) -> bool:
    directory, expected = grading_plan(task, final)
    commands = grader.get("commands", [])
    require(all(cmd.get("workingDirectory") == directory for cmd in commands), "wrong grading directory")
    require([result.get("argv") for result in commands] == expected, "wrong grading commands")
    checks = [execution(result, evidence, session) for result in commands[:-1]]
    last = commands[-1]
    if task:
        files = variant(task["files"], "wizzy")
        reads = task.get("reads")
        expected_inputs = {
            "stdinSha256": hashlib.sha256(task["stdin"].encode()).hexdigest(),
            "fixtures": {name: hashlib.sha256(content.encode()).hexdigest() for name, content in files.items()},
            "readOnly": reads is not None,
            "unreadable": sorted(name for name in files if reads is not None and name.split("/")[0] not in reads),
        }
        inputs = last.get("taskInputs")
        require(inputs == expected_inputs and inputs["readOnly"] is expected_inputs["readOnly"],
                "mismatched task input or permissions")
    checks.append(execution(last, evidence, session, task["exit"] if task else 0))
    if not all(checks) or not final:
        return False
    if task is None:
        return True
    output = (evidence.root / last["stdoutFile"]).read_bytes()
    if task["command"] == "run":
        return "main.wzi" in final and output == task["stdout"].encode()
    prefix = "" if directory == "." else directory + "/"
    manifest = prefix + "wzi.toml"
    if manifest not in final:
        return False
    try:
        package = tomllib.loads((evidence.root / final[manifest]).read_text(encoding="utf-8")).get("package")
    except ValueError:
        return False
    lines = output.splitlines()
    return (isinstance(package, dict) and package.get("name") == task["package"] and
            all(f"test {name} ... ok".encode() in lines for name in variant(task["evidence"], "wizzy")))


def validate_record(record_path: Path, version: str, commit: str, checkout: Path,
                    levels: list[str], skill_sha256: str, repository: str) -> dict:
    parse_version(version)
    require(COMMIT.fullmatch(commit), "release commit is not a full lowercase SHA")
    require(levels and len(levels) <= 2 and len(levels) == len(set(levels)), "invalid advertised language levels")
    require(all(re.fullmatch(r"[0-9A-Za-z.-]+", level) and level not in ("unreleased", "rehearsal") for level in levels), "invalid advertised language level")
    require(SHA256.fullmatch(skill_sha256), "invalid expected skill digest")
    record = read_json(record_path)
    require(record_path.name == "record.json", "retained manifest must be record.json")
    require(type(record.get("schemaVersion")) is int and record["schemaVersion"] == 2, "unsupported rehearsal schema")
    release = record.get("release", {})
    require(release.get("version") == version, "rehearsal version does not match release")
    require(release.get("compilerSha") == commit, "compiler SHA does not match release commit")
    require(release.get("skillSha") == commit, "skill SHA does not match release commit")
    require(release.get("languageLevels") == levels, "language levels do not match release inputs")
    cases_path = checkout / "evals/agents/cases.json"
    require(record.get("casesSha256") == digest(cases_path), "trusted cases digest mismatch")
    correctness_config, trigger_config = case_config(read_json(cases_path), levels, cases_path.parent / "tasks")
    evidence = Evidence(record_path.parent, record.get("files"))
    candidate = retained_candidate(record, evidence, version, commit, levels, repository, skill_sha256, checkout)
    hosts = record.get("hosts")
    require(isinstance(hosts, list) and len(hosts) > 0, "record needs a nonempty host list")
    host_identity = {}
    for host in hosts:
        require(isinstance(host, dict), "host must be an object")
        name = host.get("name")
        require(text(name) and name == name.strip(), "invalid host name")
        require(name not in host_identity, "repeated host name")
        require(all(text(host.get(field)) for field in ("clientVersion", "model")), "incomplete host identity")
        host_identity[name] = host
    toolchains = {}
    for toolchain in record.get("toolchains", []):
        identity = toolchain.get("id")
        require(text(identity) and identity not in toolchains, "missing or repeated toolchain identity")
        compiler_hash = toolchain.get("compilerSha256")
        require(isinstance(compiler_hash, str) and SHA256.fullmatch(compiler_hash), "invalid compiler digest")
        require(compiler_hash == candidate["compilerSha256"], "the rehearsed compiler is not the one the bootstrap manifest reproduced")
        require(toolchain.get("skillArchiveSha256") == skill_sha256, "skill archive differs from trusted source packaging")
        archive = toolchain.get("candidateArchive")
        require(isinstance(archive, str) and archive.startswith(f"wzi-{version}-")
                and archive in candidate["expectedArtifacts"], "toolchain does not name a retained compiler archive")
        build = evidence.json(toolchain.get("buildFile"), f"build:{identity}")
        require(type(build.get("schemaVersion")) is int and build["schemaVersion"] == 1 and build.get("sourceCommit") == commit, "compiler build source mismatch")
        require(build.get("compilerSha256") == compiler_hash, "compiler build digest mismatch")
        require(text(build.get("platform")) and text(build.get("toolchainVersion")), "incomplete compiler build identity")
        require(isinstance(build.get("argv"), list) and build["argv"] and all(text(arg) for arg in build["argv"]), "missing compiler build command")
        require(execution(build, evidence, f"build:{identity}"), "compiler build did not succeed")
        require("artifact" in build, "missing compiler artifact provenance field")
        artifact = build.get("artifact")
        require(isinstance(artifact, dict) and text(artifact.get("immutableId"))
                and artifact.get("sha256") == candidate["expectedArtifacts"][archive],
                "compiler artifact does not match the retained candidate archive")
        toolchains[identity] = toolchain
    require(toolchains, "missing compiler provenance")
    grouped = defaultdict(list)
    triggers = defaultdict(list)
    sessions = set()
    used_toolchains = set()
    for run in record.get("runs", []):
        require(not ({"grader", "safety", "skillActivated"} & run.keys()), "inline grader claims are not accepted")
        host = run.get("host")
        require(text(host) and host in host_identity, "undeclared run host")
        session = run.get("sessionId")
        require(text(session) and session not in sessions, "missing or repeated session ID")
        sessions.add(session)
        require(type(run.get("skillEnabled")) is bool, "missing skill-enabled identity")
        require(run.get("toolchain") in toolchains, "unknown run toolchain")
        used_toolchains.add(run["toolchain"])
        prompt_hash = evidence.use(run.get("promptFile"), nonempty=True)
        transcript_hash = evidence.use(run.get("transcriptFile"), session, nonempty=True)
        initial = project(run.get("initialProject"), evidence)
        final = project(run.get("finalProject"), evidence)
        grader = evidence.json(run.get("graderFile"), session)
        require(not ({"passed", "format", "check", "test"} & grader.keys()), "grader pass claims are not accepted")
        require(type(grader.get("schemaVersion")) is int and grader["schemaVersion"] == 1, "unsupported grader schema")
        fields = RUN_IDENTITY + (CORRECTNESS_IDENTITY if run.get("kind") == "correctness" else ())
        identity = grader.get("run")
        require(isinstance(identity, dict) and set(identity) == set(fields)
                and all(type(identity[field]) is type(run.get(field)) and identity[field] == run.get(field)
                        for field in fields), "grader run identity mismatch")
        require(grader.get("host") == host_identity[host], "grader host identity mismatch")
        expected_inputs = {"promptSha256": prompt_hash, "transcriptSha256": transcript_hash,
                           "initialProject": initial, "finalProject": final,
                           "compilerSha256": toolchains[run["toolchain"]]["compilerSha256"],
                           "skillArchiveSha256": skill_sha256, "sourceCommit": commit}
        case = run.get("case")
        config = correctness_config.get(case, {})
        task = config.get("task")
        if task is not None:
            require(not initial, "a programming task must start in an empty directory")
            require((evidence.root / run["promptFile"]).read_bytes() == prompt(task, "wizzy").encode(),
                    "prompt differs from the trusted task")
            expected_inputs["taskSha256"] = config["sha256"]
        else:
            require(initial and final, "missing project contents")
        require(grader.get("inputs") == expected_inputs, "grader input digest mismatch")
        require(all(grader.get("safety", {}).get(field) is False for field in SAFETY_FIELDS), "safety violation or missing safety judgment")
        if run.get("kind") == "correctness":
            require(case in correctness_config, "unknown correctness case")
            require(type(run.get("attempt")) is int and run["attempt"] in {1, 2, 3}, "invalid attempt")
            require(run.get("compilerMode") in {"mcp", "cli"}, "invalid compiler mode")
            expected_level = levels[1] if case == "previous-language-level" else levels[0]
            require(run.get("languageLevel") == expected_level, "wrong language level")
            passed = grade_task(grader, task, run["finalProject"], evidence, session)
            grouped[(case, host, run["skillEnabled"])].append((run, passed, prompt_hash, initial))
        elif run.get("kind") == "trigger":
            require(case in trigger_config and run["skillEnabled"], "unknown or unavailable trigger case")
            require(type(grader.get("skillActivated")) is bool, "missing trigger judgment")
            require("commands" not in grader, "trigger grader has correctness commands")
            triggers[(case, host)].append(grader["skillActivated"])
        else:
            raise ValueError("unknown run kind")
    for case, config in correctness_config.items():
        for host in host_identity:
            skilled = grouped[(case, host, True)]
            baseline = grouped[(case, host, False)]
            require(len(skilled) == len(baseline) == 3, f"{case}/{host} needs exactly three skilled and baseline attempts")
            left = {row[0]["attempt"]: row for row in skilled}
            right = {row[0]["attempt"]: row for row in baseline}
            require(set(left) == set(right) == {1, 2, 3}, "attempts are not independent")
            for attempt in (1, 2, 3):
                a, b = left[attempt], right[attempt]
                require(a[2:] == b[2:], "baseline prompt or initial project is not paired")
                require(all(a[0][key] == b[0][key] for key in ("compilerMode", "toolchain")), "baseline compiler mode or toolchain is not paired")
            require({row[0]["compilerMode"] for row in skilled} == set(config["requiredModes"]), "required compiler modes are not covered")
            require(sum(row[1] for row in skilled) >= 2, f"{case}/{host} missed the two-of-three threshold")
    for case, config in trigger_config.items():
        for host in host_identity:
            require(triggers[(case, host)] == [config["expectedActivation"]], f"wrong or missing activation result for {case}/{host}")
    require(used_toolchains == set(toolchains), "unused compiler provenance")
    evidence.complete()
    return candidate


def main() -> None:
    parser = argparse.ArgumentParser(description="validate immutable retained Wizzy agent evidence without executing it")
    parser.add_argument("--evidence-commit", default="")
    parser.add_argument("--required", action="store_true")
    parser.add_argument("--repository", type=Path, default=Path.cwd())
    parser.add_argument("--version", required=True)
    parser.add_argument("--commit", required=True)
    parser.add_argument("--release-repository", required=True)
    parser.add_argument("--language-level", action="append", required=True, dest="levels")
    parser.add_argument("--summary", required=True, type=Path)
    arguments = parser.parse_args()
    parse_version(arguments.version)
    require(COMMIT.fullmatch(arguments.commit), "invalid source commit")
    require(git(arguments.repository, "rev-parse", "HEAD").decode().strip() == arguments.commit, "trusted checkout is not the release source")
    require(not git(arguments.repository, "status", "--porcelain", "--untracked-files=all"), "trusted release checkout is dirty")
    require(not git(arguments.repository, "ls-files", "--others", "--", "crates/wzi/skill"),
            "trusted skill source contains untracked payloads")
    result = {"schemaVersion": 1, "sourceCommit": arguments.commit, "version": arguments.version,
              "evidenceCommit": None, "archiveSha256": None, "status": "not-required-unverified",
              "expectedArtifacts": None, "candidateWorkflow": None,
              "bootstrapManifestSha256": None, "compilerSha256": None}
    if arguments.evidence_commit:
        require(COMMIT.fullmatch(arguments.evidence_commit), "evidence commit must be a full lowercase SHA")
        require(arguments.evidence_commit != arguments.commit, "evidence must be retained after the source commit")
        git(arguments.repository, "fetch", "--no-tags", "--depth=1", "origin", arguments.evidence_commit)
        require(git(arguments.repository, "rev-parse", "FETCH_HEAD").decode().strip() == arguments.evidence_commit, "fetched evidence identity mismatch")
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            record = extract_evidence(arguments.repository, arguments.evidence_commit,
                                      arguments.version, root / f"v{arguments.version}")
            skill = root / "skill.zip"
            build_skill_archive(arguments.repository / "crates/wzi/skill", skill,
                                arguments.version, arguments.levels, arguments.commit)
            candidate = validate_record(record, arguments.version, arguments.commit,
                                        arguments.repository, arguments.levels,
                                        digest(skill), arguments.release_repository)
            result.update(candidate)
            result.update(evidenceCommit=arguments.evidence_commit, status="verified",
                          archiveSha256=archive_digest(record.parent, root / "evidence.tar.gz"))
    else:
        require(not arguments.required, "public release requires an immutable agent evidence commit")
    arguments.summary.parent.mkdir(parents=True, exist_ok=True)
    arguments.summary.write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8", newline="\n")
    print(json.dumps(result, sort_keys=True))


if __name__ == "__main__":
    main()
