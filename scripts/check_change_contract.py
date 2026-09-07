#!/usr/bin/env python3
"""Compare a committed candidate with its task contract, reading Git data only.

The report says whether every path changed between the contract's base commit
and the candidate commit is one the contract allows. That is all it says: no
test, acceptance criterion, or review is evaluated, and a wrong change inside
an allowed file is invisible here. Exit 0 is within scope, 1 is out of scope,
and 2 means the comparison could not be made.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import subprocess
import sys
import traceback
from collections.abc import Mapping
from dataclasses import dataclass, field
from pathlib import Path

SCHEMA_VERSION = 1
CONTRACT_FIELDS = ("schemaVersion", "baseCommit", "objective", "allowedPaths", "acceptance")
COMMIT_ID = re.compile(r"[0-9a-f]{40}")
DIGEST = re.compile(r"[0-9a-f]{64}")
MODE = re.compile(r"[0-7]{6}")
DRIVE = re.compile(r"[A-Za-z]:")
WILDCARD_CHARACTERS = frozenset("*?[]")
CHANGE_STATUSES = frozenset("ADMT")
STATUS_PATH_FIELD = {"1": 8, "2": 9, "u": 10}
STATUS_KINDS = {"1": "changed", "2": "renamed", "u": "unmerged", "?": "untracked", "!": "ignored"}

WITHIN = "within-declared-paths"
OUT_OF_SCOPE = "out-of-scope"
NOT_EVALUATED = "not-evaluated"

EXIT_WITHIN = 0
EXIT_OUT_OF_SCOPE = 1
EXIT_ERROR = 2

GIT_TIMEOUT_SECONDS = 600
# The variables that select the reviewer's own configuration files stay in force. Every
# other inherited GIT_* variable can redirect the repository, its objects, refs, index, or
# configuration away from what --repo names, so none of them reaches Git.
KEPT_GIT_VARIABLES = frozenset({"GIT_CONFIG_GLOBAL", "GIT_CONFIG_SYSTEM", "GIT_CONFIG_NOSYSTEM"})

LIMITATIONS = (
    "within-declared-paths means only that every path changed between baseCommit and "
    "headCommit is listed in allowedPaths",
    "no test, build, acceptance criterion, or owner review was evaluated; "
    "acceptanceStatus is always not-evaluated",
    "a wrong change inside an allowed file is not detected",
    "files matched by ignore rules are not inspected; this is not a hermetic build check",
    "symlink and submodule entries are reported as Git records and are not followed",
    "Git reads are bound to the work tree and Git directory that --repo resolves to; "
    "replacement refs and inherited GIT_* variables other than the configuration-file "
    "selectors are ignored",
    "the git executable on PATH, its configuration files, and the checkout's own .git "
    "directory are the reviewer's and are trusted, not verified",
    "validatorSha256 identifies the copy of this script that ran; it does not make that "
    "copy trusted",
)


class CheckError(Exception):
    def __init__(self, code: str, message: str, details: list[str] | None = None):
        super().__init__(message)
        self.code = code
        self.message = message
        self.details = details or []


@dataclass(frozen=True)
class Contract:
    base_commit: str
    objective: str
    allowed_paths: tuple[str, ...]
    acceptance: tuple[str, ...]


@dataclass(frozen=True)
class Change:
    path: str
    status: str
    old_mode: str
    new_mode: str
    old_object: str
    new_object: str


def display_path(path: str) -> str:
    escaped = path.encode("unicode_escape").decode("ascii").replace('"', '\\"')
    return f'"{escaped}"'


def invalid_path_reason(path: str) -> str | None:
    if path == "":
        return "empty"
    if "\0" in path:
        return "contains NUL"
    if "\\" in path:
        return "contains a backslash"
    if path.startswith("/"):
        return "absolute"
    if DRIVE.match(path):
        return "drive-qualified"
    if any(character in WILDCARD_CHARACTERS for character in path):
        return "contains wildcard syntax"
    for component in path.split("/"):
        if component == "":
            return "has an empty component (leading, trailing, or doubled slash)"
        if component in (".", ".."):
            return f"has a {component!r} component"
    return None


def reject_duplicate_keys(pairs: list[tuple[str, object]]) -> dict[str, object]:
    document: dict[str, object] = {}
    for key, value in pairs:
        if key in document:
            raise ValueError(f"duplicate key {key!r}")
        document[key] = value
    return document


def parse_contract(document: object) -> Contract:
    if not isinstance(document, dict):
        raise CheckError("contract-invalid", "the contract must be a JSON object")
    unknown = sorted(set(document) - set(CONTRACT_FIELDS))
    missing = [field for field in CONTRACT_FIELDS if field not in document]
    if unknown or missing:
        raise CheckError(
            "contract-invalid", f"unknown fields {unknown}, missing fields {missing}"
        )
    version = document["schemaVersion"]
    if isinstance(version, bool) or not isinstance(version, int) or version != SCHEMA_VERSION:
        raise CheckError(
            "contract-invalid", f"schemaVersion must be the integer {SCHEMA_VERSION}"
        )
    base = document["baseCommit"]
    if not isinstance(base, str) or not COMMIT_ID.fullmatch(base):
        raise CheckError(
            "contract-invalid", "baseCommit must be a full lowercase 40-character commit id"
        )
    objective = document["objective"]
    if not isinstance(objective, str) or not objective.strip():
        raise CheckError("contract-invalid", "objective must be a nonempty string")
    acceptance = document["acceptance"]
    if (
        not isinstance(acceptance, list)
        or not acceptance
        or any(not isinstance(item, str) or not item.strip() for item in acceptance)
    ):
        raise CheckError(
            "contract-invalid", "acceptance must be a nonempty list of nonempty strings"
        )
    allowed = document["allowedPaths"]
    if not isinstance(allowed, list) or not allowed:
        raise CheckError("contract-invalid", "allowedPaths must be a nonempty list")
    problems = []
    for item in allowed:
        if not isinstance(item, str):
            problems.append(f"{item!r}: not a string")
            continue
        reason = invalid_path_reason(item)
        if reason is not None:
            problems.append(f"{display_path(item)}: {reason}")
    repeated = sorted({item for item in allowed if isinstance(item, str) and allowed.count(item) > 1})
    if repeated:
        problems.append("listed more than once: " + ", ".join(display_path(item) for item in repeated))
    if problems:
        raise CheckError("contract-invalid", "allowedPaths is invalid", problems)
    return Contract(base, objective, tuple(allowed), tuple(acceptance))


def load_contract(path: Path, expected_digest: str) -> tuple[Contract, str]:
    try:
        raw = path.read_bytes()
    except OSError as error:
        raise CheckError("contract-unreadable", f"cannot read {path}: {error}") from None
    digest = hashlib.sha256(raw).hexdigest()
    if digest != expected_digest:
        raise CheckError(
            "contract-digest-mismatch",
            f"contract {path} has sha256 {digest}, expected {expected_digest}; "
            "its contents were not read",
        )
    try:
        text = raw.decode("utf-8")
    except UnicodeDecodeError as error:
        raise CheckError("contract-invalid", f"contract is not UTF-8: {error}") from None
    try:
        document = json.loads(text, object_pairs_hook=reject_duplicate_keys)
    except ValueError as error:
        raise CheckError("contract-invalid", f"contract is not valid JSON: {error}") from None
    return parse_contract(document), digest


@dataclass(frozen=True)
class GitContext:
    """Where Git runs and, once resolved, the one repository every read is bound to."""

    directory: Path
    environment: dict[str, str] = field(repr=False)
    git_dir: Path | None = None
    work_tree: Path | None = None

    def bind(self, git_dir: Path, work_tree: Path) -> GitContext:
        return GitContext(work_tree, self.environment, git_dir, work_tree)

    def command(self, arguments: list[str]) -> list[str]:
        command = ["git", "--no-optional-locks", "--no-replace-objects", "-c", "core.fsmonitor=false"]
        if self.git_dir is not None and self.work_tree is not None:
            command += [f"--git-dir={self.git_dir}", f"--work-tree={self.work_tree}"]
        return [*command, "-C", str(self.directory), *arguments]


def git_environment(inherited: Mapping[str, str]) -> dict[str, str]:
    environment = {
        key: value
        for key, value in inherited.items()
        if not key.startswith("GIT_") or key in KEPT_GIT_VARIABLES
    }
    environment.update(
        {"GIT_TERMINAL_PROMPT": "0", "GIT_NO_REPLACE_OBJECTS": "1", "GIT_OPTIONAL_LOCKS": "0"}
    )
    return environment


def run_git(
    context: GitContext, arguments: list[str], allowed_exit_codes: tuple[int, ...] = (0,)
) -> tuple[int, bytes, str]:
    try:
        completed = subprocess.run(
            context.command(arguments),
            capture_output=True,
            check=False,
            stdin=subprocess.DEVNULL,
            env=context.environment,
            timeout=GIT_TIMEOUT_SECONDS,
        )
    except FileNotFoundError:
        raise CheckError("git-unavailable", "the git executable was not found on PATH") from None
    except subprocess.TimeoutExpired:
        raise CheckError(
            "git-timeout",
            f"git {' '.join(arguments)} did not finish within {GIT_TIMEOUT_SECONDS} seconds",
        ) from None
    except OSError as error:
        raise CheckError("git-unavailable", f"cannot run git: {error}") from None
    stderr = completed.stderr.decode("utf-8", "replace").strip()
    if completed.returncode not in allowed_exit_codes:
        raise CheckError(
            "git-failure",
            f"git {' '.join(arguments)} exited with {completed.returncode}: "
            f"{stderr or 'no error output'}",
        )
    return completed.returncode, completed.stdout, stderr


def git_line(context: GitContext, arguments: list[str]) -> str:
    _, output, _ = run_git(context, arguments)
    return output.decode("utf-8", "surrogateescape").strip()


def repository_context(repository: Path) -> GitContext:
    if not repository.is_dir():
        raise CheckError("repository-invalid", f"{repository} is not a directory")
    context = GitContext(repository, git_environment(os.environ))
    if git_line(context, ["rev-parse", "--is-inside-work-tree"]) != "true":
        raise CheckError("repository-invalid", f"{repository} is not inside a Git work tree")
    work_tree = Path(git_line(context, ["rev-parse", "--show-toplevel"]))
    git_dir = Path(git_line(context, ["rev-parse", "--absolute-git-dir"]))
    return context.bind(git_dir, work_tree)


def require_commit(context: GitContext, oid: str, role: str) -> None:
    code, output, stderr = run_git(context, ["cat-file", "-t", oid], allowed_exit_codes=(0, 128))
    if code != 0:
        raise CheckError(
            "revision-invalid", f"{role} {oid} is not an object in this repository: {stderr}"
        )
    kind = output.decode("ascii", "replace").strip()
    if kind != "commit":
        raise CheckError("revision-invalid", f"{role} {oid} is a {kind}, not a commit")


def require_ancestor(context: GitContext, base: str, head: str) -> None:
    code, _, _ = run_git(
        context, ["merge-base", "--is-ancestor", base, head], allowed_exit_codes=(0, 1)
    )
    if code != 0:
        raise CheckError("base-not-ancestor", f"base {base} is not an ancestor of head {head}")


def decode_path(raw: bytes) -> str:
    try:
        return raw.decode("utf-8")
    except UnicodeDecodeError:
        raise CheckError("path-encoding", f"a path is not valid UTF-8: {raw!r}") from None


def split_records(raw: bytes) -> list[bytes]:
    if raw == b"":
        return []
    if not raw.endswith(b"\0"):
        raise CheckError("git-output", "git output was not NUL-terminated")
    return raw[:-1].split(b"\0")


def parse_status(raw: bytes) -> list[tuple[str, str]]:
    fields = split_records(raw)
    entries = []
    index = 0
    while index < len(fields):
        entry = fields[index]
        index += 1
        kind = entry[:1].decode("ascii", "replace")
        if kind == "#":
            continue
        if kind in ("?", "!"):
            path = entry[2:]
        elif kind in STATUS_PATH_FIELD:
            parts = entry.split(b" ", STATUS_PATH_FIELD[kind])
            if len(parts) != STATUS_PATH_FIELD[kind] + 1:
                raise CheckError("git-output", f"malformed status entry {entry!r}")
            path = parts[-1]
            if kind == "2":
                if index >= len(fields):
                    raise CheckError("git-output", "rename status entry without its original path")
                index += 1
        else:
            raise CheckError("git-output", f"unrecognized status entry {entry!r}")
        entries.append((STATUS_KINDS[kind], decode_path(path)))
    return entries


def parse_raw_diff(raw: bytes) -> list[Change]:
    fields = split_records(raw)
    changes = []
    index = 0
    while index < len(fields):
        header = fields[index]
        parts = header[1:].split(b" ") if header.startswith(b":") else []
        if len(parts) != 5:
            raise CheckError("git-output", f"malformed diff record {header!r}")
        old_mode, new_mode, old_object, new_object, status = (
            part.decode("ascii", "replace") for part in parts
        )
        if status not in CHANGE_STATUSES:
            raise CheckError(
                "git-output",
                f"unexpected diff status {status!r}; renames and copies must stay disabled",
            )
        if not (MODE.fullmatch(old_mode) and MODE.fullmatch(new_mode)):
            raise CheckError("git-output", f"malformed modes in diff record {header!r}")
        if not (COMMIT_ID.fullmatch(old_object) and COMMIT_ID.fullmatch(new_object)):
            raise CheckError("git-output", f"abbreviated object ids in diff record {header!r}")
        if index + 1 >= len(fields):
            raise CheckError("git-output", f"diff record without a path {header!r}")
        path = decode_path(fields[index + 1])
        index += 2
        changes.append(Change(path, status, old_mode, new_mode, old_object, new_object))
    return sorted(changes, key=lambda change: change.path)


def changes_between(context: GitContext, base: str, head: str) -> list[Change]:
    _, output, _ = run_git(
        context,
        [
            "diff-tree",
            "-r",
            "-z",
            "--no-renames",
            "--no-abbrev",
            "--no-ext-diff",
            "--no-textconv",
            "--no-relative",
            "--ignore-submodules=none",
            base,
            head,
            "--",
        ],
    )
    return parse_raw_diff(output)


def verify_checkout(context: GitContext, head: str, stage: str) -> None:
    actual = git_line(context, ["rev-parse", "--verify", "HEAD"])
    if actual != head:
        raise CheckError(
            "head-mismatch",
            f"checked-out HEAD is {actual}, not the requested candidate {head} ({stage})",
        )
    _, output, _ = run_git(
        context,
        ["status", "--porcelain=v2", "-z", "--untracked-files=all", "--ignore-submodules=none"],
    )
    entries = parse_status(output)
    if entries:
        raise CheckError(
            "repository-dirty",
            f"the working tree is not a clean checkout of {head} ({stage})",
            [f"{kind} {display_path(path)}" for kind, path in entries],
        )


def build_report(
    contract: Contract,
    contract_digest: str,
    validator_digest: str,
    head: str,
    base_tree: str,
    head_tree: str,
    changes: list[Change],
) -> dict[str, object]:
    allowed = set(contract.allowed_paths)
    out_of_scope = [change.path for change in changes if change.path not in allowed]
    return {
        "schemaVersion": SCHEMA_VERSION,
        "baseCommit": contract.base_commit,
        "headCommit": head,
        "baseTree": base_tree,
        "headTree": head_tree,
        "contractSha256": contract_digest,
        "validatorSha256": validator_digest,
        "objective": contract.objective,
        "allowedPaths": list(contract.allowed_paths),
        "scopeStatus": OUT_OF_SCOPE if out_of_scope else WITHIN,
        "acceptanceStatus": NOT_EVALUATED,
        "changes": [
            {
                "path": change.path,
                "status": change.status,
                "oldMode": change.old_mode,
                "newMode": change.new_mode,
                "oldObject": change.old_object,
                "newObject": change.new_object,
            }
            for change in changes
        ],
        "outOfScope": out_of_scope,
        "limitations": list(LIMITATIONS),
    }


def check(repository: Path, contract_path: Path, expected_digest: str, head: str) -> dict[str, object]:
    if not DIGEST.fullmatch(expected_digest):
        raise CheckError(
            "digest-format", "--expected-contract-sha256 must be 64 lowercase hex characters"
        )
    if not COMMIT_ID.fullmatch(head):
        raise CheckError(
            "revision-format",
            "--head must be a full lowercase 40-character commit id; branch names, tags, "
            "and abbreviated ids are not accepted",
        )
    contract, contract_digest = load_contract(contract_path, expected_digest)
    validator_digest = hashlib.sha256(Path(__file__).read_bytes()).hexdigest()
    context = repository_context(repository)
    require_commit(context, contract.base_commit, "baseCommit")
    require_commit(context, head, "head")
    require_ancestor(context, contract.base_commit, head)
    verify_checkout(context, head, "before comparing")
    base_tree = git_line(context, ["rev-parse", "--verify", f"{contract.base_commit}^{{tree}}"])
    head_tree = git_line(context, ["rev-parse", "--verify", f"{head}^{{tree}}"])
    changes = changes_between(context, contract.base_commit, head)
    verify_checkout(context, head, "after comparing")
    return build_report(
        contract, contract_digest, validator_digest, head, base_tree, head_tree, changes
    )


def render_report(report: dict[str, object]) -> str:
    changes = report["changes"]
    out_of_scope = report["outOfScope"]
    lines = [
        f"objective: {report['objective']}",
        f"base commit: {report['baseCommit']} (tree {report['baseTree']})",
        f"head commit: {report['headCommit']} (tree {report['headTree']})",
        f"contract sha256: {report['contractSha256']}",
        f"validator sha256: {report['validatorSha256']}",
        f"allowed paths ({len(report['allowedPaths'])}):",
        *(f"  {display_path(path)}" for path in report["allowedPaths"]),
        f"changed paths ({len(changes)}):",
        *(
            f"  {change['status']} {change['oldMode']}->{change['newMode']} "
            f"{change['oldObject'][:12]}..{change['newObject'][:12]} {display_path(change['path'])}"
            for change in changes
        ),
        *(["  (none)"] if not changes else []),
        f"out of scope ({len(out_of_scope)}):",
        *(f"  {display_path(path)}" for path in out_of_scope),
        *(["  (none)"] if not out_of_scope else []),
        f"scope status: {report['scopeStatus']}",
        f"acceptance status: {report['acceptanceStatus']}",
        "what this report does not say:",
        *(f"  - {limitation}" for limitation in report["limitations"]),
    ]
    return "\n".join(lines) + "\n"


def emit_error(error: CheckError, as_json: bool) -> None:
    if as_json:
        document = {
            "schemaVersion": SCHEMA_VERSION,
            "error": {"code": error.code, "message": error.message, "details": error.details},
        }
        sys.stdout.write(json.dumps(document, indent=2, sort_keys=True) + "\n")
        return
    sys.stderr.write(f"error [{error.code}]: {error.message}\n")
    for detail in error.details:
        sys.stderr.write(f"  {detail}\n")


def main(argv: list[str] | None = None) -> int:
    for stream in (sys.stdout, sys.stderr):
        if hasattr(stream, "reconfigure"):
            stream.reconfigure(errors="backslashreplace")
    parser = argparse.ArgumentParser(
        description="report whether every path changed from a task's base commit to a "
        "candidate commit is allowed by the task contract; scope only, never correctness"
    )
    parser.add_argument(
        "--repo", default=".", help="a directory inside the repository work tree (default: .)"
    )
    parser.add_argument("--contract", required=True, help="the task contract JSON file")
    parser.add_argument(
        "--expected-contract-sha256",
        required=True,
        help="the contract digest recorded with the original request",
    )
    parser.add_argument("--head", required=True, help="the full 40-character candidate commit id")
    parser.add_argument("--json", action="store_true", help="emit the structured report")
    arguments = parser.parse_args(argv)
    try:
        report = check(
            Path(arguments.repo),
            Path(arguments.contract),
            arguments.expected_contract_sha256,
            arguments.head,
        )
    except CheckError as error:
        emit_error(error, arguments.json)
        return EXIT_ERROR
    except Exception as error:  # a crash must never exit 1, which means out of scope
        traceback.print_exc()
        emit_error(CheckError("internal-error", f"{type(error).__name__}: {error}"), arguments.json)
        return EXIT_ERROR
    if arguments.json:
        sys.stdout.write(json.dumps(report, indent=2, sort_keys=True) + "\n")
    else:
        sys.stdout.write(render_report(report))
    return EXIT_OUT_OF_SCOPE if report["outOfScope"] else EXIT_WITHIN


if __name__ == "__main__":
    sys.exit(main())
