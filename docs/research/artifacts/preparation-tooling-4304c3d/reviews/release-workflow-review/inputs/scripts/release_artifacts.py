#!/usr/bin/env python3

import argparse
import json
import re
import stat
from pathlib import Path

from agent_rehearsal_evidence import COMMIT, SHA256, Evidence, digest, read_json, require
from release_version import parse_version


WORKFLOW = ".github/workflows/release.yml"


def artifact_name(name: str, version: str) -> bool:
    return isinstance(name, str) and (
        name == f"wizzy-language-skill-{version}.zip"
        or re.fullmatch(rf"wzi-{re.escape(version)}-[a-z0-9_-]+(?:\.tar\.gz|\.zip)", name) is not None
    )


def artifact_manifest(value: dict, version: str) -> dict:
    require(isinstance(value, dict) and bool(value), "missing candidate archive manifest")
    for name, sha in value.items():
        require(artifact_name(name, version), f"unexpected candidate archive name: {name}")
        require(isinstance(sha, str) and SHA256.fullmatch(sha), f"invalid candidate archive digest: {name}")
    return value


def archives(root: Path, version: str) -> dict:
    require(root.is_dir() and not root.is_symlink() and not root.is_junction(), "archive root must be a regular directory")
    result = {}
    for path in sorted(root.iterdir()):
        require(stat.S_ISREG(path.lstat().st_mode) and not path.is_junction(), "archive directory contains a non-regular file")
        if path.name == "SHA256SUMS":
            continue
        require(artifact_name(path.name, version), f"unexpected release artifact: {path.name}")
        result[path.name] = digest(path)
    return artifact_manifest(result, version)


def checksums(path: Path, version: str) -> dict:
    result = {}
    for line in path.read_text(encoding="utf-8").splitlines():
        match = re.fullmatch(r"([0-9a-f]{64})  (.+)", line)
        require(match is not None, "malformed retained checksum line")
        sha, name = match.groups()
        require(name not in result, f"duplicate retained archive: {name}")
        result[name] = sha
    return artifact_manifest(result, version)


def workflow_identity(value: dict, version: str, commit: str, levels: list[str], repository: str) -> None:
    parse_version(version)
    require(isinstance(value, dict) and type(value.get("schemaVersion")) is int and value["schemaVersion"] == 1,
            "unsupported candidate workflow provenance")
    require(value.get("repository") == repository and re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", repository),
            "candidate repository mismatch")
    require(value.get("workflow") == WORKFLOW, "candidate did not use the official release workflow")
    require(value.get("event") == "workflow_dispatch", "candidate was not an official manual build")
    require(value.get("sourceCommit") == commit and COMMIT.fullmatch(commit), "candidate source mismatch")
    require(value.get("version") == version, "candidate version mismatch")
    require(value.get("languageLevels") == levels, "candidate language levels mismatch")
    require(all(type(value.get(key)) is int and value[key] > 0 for key in ("runId", "runAttempt")),
            "candidate workflow run identity is incomplete")


def retained_candidate(record: dict, evidence: Evidence, version: str, commit: str,
                       levels: list[str], repository: str, skill_sha256: str) -> dict:
    candidate = record.get("candidate", {})
    manifest_file = candidate.get("checksumsFile")
    manifest_sha = evidence.use(manifest_file, "candidate", nonempty=True)
    expected = checksums(evidence.root / manifest_file, version)
    provenance = evidence.json(candidate.get("provenanceFile"), "candidate")
    workflow_identity(provenance, version, commit, levels, repository)
    require(provenance.get("checksumsSha256") == manifest_sha, "candidate provenance checksum digest mismatch")
    skill_name = f"wizzy-language-skill-{version}.zip"
    require(expected.get(skill_name) == skill_sha256, "candidate skill archive differs from trusted source packaging")
    require(any(name.startswith(f"wzi-{version}-") for name in expected), "candidate has no compiler archive")
    return {"expectedArtifacts": expected, "candidateWorkflow": provenance}


def capture(root: Path, output: Path, version: str, commit: str, levels: list[str],
            repository: str, run_id: int, run_attempt: int, event: str) -> dict:
    parse_version(version)
    require(COMMIT.fullmatch(commit), "invalid release source identity")
    require(re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", repository), "invalid release repository")
    require(type(run_id) is int and type(run_attempt) is int and run_id > 0 and run_attempt > 0, "invalid workflow run identity")
    require(event in {"push", "workflow_dispatch"}, "unexpected release workflow event")
    require(levels and len(levels) <= 2 and len(levels) == len(set(levels))
            and all(re.fullmatch(r"[0-9A-Za-z.-]+", level) and level != "unreleased" for level in levels),
            "invalid release language levels")
    root_identity = root.resolve()
    output_identity = output.parent.resolve() / output.name
    require(output_identity != root_identity and root_identity not in output_identity.parents,
            "workflow provenance must stay outside the public artifact directory")
    require(not output.is_symlink() and not output.is_junction(), "workflow provenance output must not be linked")
    files = archives(root, version)
    manifest = root / "SHA256SUMS"
    manifest.write_text("".join(f"{sha}  {name}\n" for name, sha in sorted(files.items())),
                        encoding="utf-8", newline="\n")
    provenance = {"schemaVersion": 1, "repository": repository, "workflow": WORKFLOW, "event": event,
                  "runId": run_id, "runAttempt": run_attempt, "sourceCommit": commit,
                  "version": version, "languageLevels": levels, "checksumsSha256": digest(manifest)}
    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_text(json.dumps(provenance, indent=2) + "\n", encoding="utf-8", newline="\n")
    return files


def compare(root: Path, summary: Path, version: str, commit: str, evidence_commit: str,
            allow_unverified: bool = False, subset: bool = False) -> bool:
    parse_version(version)
    record = read_json(summary)
    require(type(record.get("schemaVersion")) is int and record["schemaVersion"] == 1, "unsupported rehearsal summary")
    require(record.get("sourceCommit") == commit and COMMIT.fullmatch(commit), "archive summary source mismatch")
    require(record.get("version") == version, "archive summary version mismatch")
    if record.get("status") == "not-required-unverified":
        require(allow_unverified and not evidence_commit, "unverified evidence cannot authorize public archive promotion")
        require(all(record.get(key) is None for key in ("evidenceCommit", "archiveSha256", "expectedArtifacts", "candidateWorkflow")),
                "unverified summary contains verified evidence claims")
        return False
    require(record.get("status") == "verified", "unknown rehearsal verification status")
    require(COMMIT.fullmatch(evidence_commit) and record.get("evidenceCommit") == evidence_commit,
            "archive summary evidence commit mismatch")
    require(isinstance(record.get("archiveSha256"), str) and SHA256.fullmatch(record["archiveSha256"]),
            "missing retained evidence archive digest")
    expected = artifact_manifest(record.get("expectedArtifacts"), version)
    actual = archives(root, version)
    require(set(actual) <= set(expected) if subset else set(actual) == set(expected),
            f"candidate archive set mismatch: unexpected={sorted(set(actual) - set(expected))}, missing={sorted(set(expected) - set(actual)) if not subset else []}")
    for name, sha in actual.items():
        require(sha == expected[name], f"candidate archive bytes differ: {name}; rebuild differences cannot be promoted")
    return True


def main() -> None:
    parser = argparse.ArgumentParser(description="capture and compare exact official candidate archive bytes")
    commands = parser.add_subparsers(dest="operation", required=True)
    capture_parser = commands.add_parser("capture")
    compare_parser = commands.add_parser("compare")
    for command in (capture_parser, compare_parser):
        command.add_argument("--root", type=Path, required=True)
        command.add_argument("--version", required=True)
        command.add_argument("--commit", required=True)
    capture_parser.add_argument("--provenance", type=Path, required=True)
    capture_parser.add_argument("--language-level", action="append", required=True, dest="levels")
    capture_parser.add_argument("--repository", required=True)
    capture_parser.add_argument("--run-id", type=int, required=True)
    capture_parser.add_argument("--run-attempt", type=int, required=True)
    capture_parser.add_argument("--event", required=True)
    compare_parser.add_argument("--summary", type=Path, required=True)
    compare_parser.add_argument("--evidence-commit", default="")
    compare_parser.add_argument("--allow-unverified", action="store_true")
    compare_parser.add_argument("--subset", action="store_true")
    arguments = parser.parse_args()
    if arguments.operation == "capture":
        files = capture(arguments.root, arguments.provenance, arguments.version, arguments.commit,
                        arguments.levels, arguments.repository, arguments.run_id, arguments.run_attempt, arguments.event)
        print(f"captured {len(files)} official release archive digests")
    else:
        verified = compare(arguments.root, arguments.summary, arguments.version, arguments.commit,
                           arguments.evidence_commit, arguments.allow_unverified, arguments.subset)
        print("candidate archive bytes verified" if verified else "archive comparison not required; rehearsal remains unverified")


if __name__ == "__main__":
    main()
