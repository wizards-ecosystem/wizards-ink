#!/usr/bin/env python3

import argparse
import json
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

from agent_rehearsal_evidence import COMMIT, require
from release_version import parse_version


MAX_SUMMARY_BYTES = 4 * 1024 * 1024


def signed_evidence(tag: str, commit: str, response: dict) -> str:
    require(tag.startswith("v") and COMMIT.fullmatch(commit), "invalid release identity")
    parse_version(tag[1:])
    verification = response["verification"]
    require(verification["verified"] is True and response["tag"] == tag
            and response["object"]["type"] == "commit" and response["object"]["sha"] == commit,
            "GitHub must verify a signed tag on the release commit")
    payload = verification.get("payload")
    require(isinstance(payload, str) and payload.startswith(f"object {commit}\ntype commit\ntag {tag}\n"),
            "signed payload does not identify this release")
    annotation = payload.partition("\n\n")[2]
    lines = [line for line in annotation.split("\n") if line.lstrip().lower().startswith("wizzy-agent-evidence")]
    require(len(lines) == 1, "signed tag requires one Wizzy-Agent-Evidence line")
    match = re.fullmatch(r"Wizzy-Agent-Evidence: ([0-9a-f]{40})", lines[0])
    require(match is not None and match[1] != commit, "invalid evidence commit in signed tag")
    return match[1]


def git(repository: Path, *args: str, index: Path | None = None, data: bytes | None = None) -> bytes:
    return subprocess.run(
        ["git", "--no-replace-objects", "-C", str(repository), *args],
        env={**os.environ, "GIT_INDEX_FILE": str(index)} if index else None,
        input=data, stdout=subprocess.PIPE, check=True,
    ).stdout


def summary_path(version: str) -> str:
    parse_version(version)
    return f"evals/agents/retained/v{version}/summary.json"


def summary_tree(repository: Path, source: str, path: str, blob: str) -> str:
    require(COMMIT.fullmatch(source) and git(repository, "cat-file", "-t", source) == b"commit\n",
            "source must identify a commit")
    require(not git(repository, "ls-tree", source, "--", path), "source already contains the summary")
    with tempfile.TemporaryDirectory() as temporary:
        index = Path(temporary) / "index"
        git(repository, "read-tree", source, index=index)
        git(repository, "update-index", "--add", "--cacheinfo", "100644", blob, path, index=index)
        return git(repository, "write-tree", index=index).decode().strip()


def extract_summary(repository: Path, source_commit: str, evidence_commit: str,
                    version: str, destination: Path) -> Path:
    path = summary_path(version)
    require(COMMIT.fullmatch(evidence_commit) and git(repository, "cat-file", "-t", evidence_commit) == b"commit\n",
            "evidence must identify a commit")
    # Read raw parents even when a depth-one fetch marks the evidence as a shallow root.
    headers = git(repository, "cat-file", "commit", evidence_commit).partition(b"\n\n")[0].splitlines()
    parents = [line for line in headers if line.startswith(b"parent ")]
    require(parents == [f"parent {source_commit}".encode()], "the sole evidence parent must be the release commit")
    blob = git(repository, "rev-parse", "--verify", f"{evidence_commit}:{path}").decode().strip()
    require(git(repository, "cat-file", "-t", blob) == b"blob\n"
            and 0 < int(git(repository, "cat-file", "-s", blob)) <= MAX_SUMMARY_BYTES,
            "missing or oversized summary blob")
    expected = summary_tree(repository, source_commit, path, blob)
    require(headers[0] == f"tree {expected}".encode(), "evidence must add only the regular summary blob")
    destination.mkdir(parents=True, exist_ok=False)
    target = destination / "summary.json"
    target.write_bytes(git(repository, "cat-file", "blob", blob))
    return target


def main() -> None:
    from validate_agent_rehearsal import release_arguments, trusted_skill, validate_summary_bytes

    parser = argparse.ArgumentParser(description="bind a public rehearsal summary to its release commit")
    commands = parser.add_subparsers(dest="operation", required=True)
    tag = commands.add_parser("tag", help="read the GitHub Git tag API response from stdin")
    tag.add_argument("--tag", required=True)
    tag.add_argument("--commit", required=True)
    create = commands.add_parser("create", help="write a validated evidence commit without moving a ref")
    create.add_argument("--record", type=Path, required=True)
    create.add_argument("--review", type=Path, required=True)
    create.add_argument("--clients", type=Path, required=True)
    validate = commands.add_parser("validate", help="check a local evidence commit before publication")
    validate.add_argument("--evidence-commit", required=True)
    for command in (create, validate):
        release_arguments(command)
    args = parser.parse_args()
    if args.operation == "tag":
        print(signed_evidence(args.tag, args.commit, json.load(sys.stdin)))
        return

    checkout = args.repository
    skill = trusted_skill(checkout, args.version, args.levels, args.commit)
    identity = (args.version, args.commit, checkout, args.levels, skill, args.release_repository)
    with tempfile.TemporaryDirectory() as temporary:
        destination = Path(temporary) / "evidence"
        if args.operation == "create":
            from export_agent_rehearsal import export_summary

            summary = Path(temporary) / "summary.json"
            export_summary(args.record, args.review, args.clients, summary, *identity)
            data = summary.read_bytes()
            validate_summary_bytes(data, *identity)
            blob = git(checkout, "hash-object", "-w", "--stdin", data=data).decode().strip()
            tree = summary_tree(checkout, args.commit, summary_path(args.version), blob)
            evidence = git(checkout, "commit-tree", tree, "-p", args.commit, "-m",
                           f"Retain the validated agent summary for v{args.version}").decode().strip()
            extracted = extract_summary(checkout, args.commit, evidence, args.version, destination)
            require(extracted.read_bytes() == data, "committed summary differs from the validated payload")
        else:
            evidence = args.evidence_commit
            extracted = extract_summary(checkout, args.commit, evidence, args.version, destination)
            validate_summary_bytes(extracted.read_bytes(), *identity)
        print(evidence)


if __name__ == "__main__":
    main()
