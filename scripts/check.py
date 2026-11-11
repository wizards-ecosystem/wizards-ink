"""Run the checks a change needs, at the tier it has reached (ADR-0148).

`commit` (the default) derives the checks from the paths changed since the base:
formatting, Clippy on each touched crate, and only the tests that cover the change.
`merge` runs once, on the day's combined tree before `main` moves to it (ADR-0150), and
what it runs follows the tracked paths changed since the base (ADR-0173): the full suite
for a source change, the site workflow's blocking steps for a documentation or site
change, with the documentation tests when the full suite does not run, and the script
tests, lane check and agent reference check every time. The full suite's WebAssembly Clippy pass needs the
`wasm32-unknown-unknown` target installed, which rustup does from `rust-toolchain.toml`.

A pass is stamped against the exact tree state, so running the same tier again on an
unchanged tree does nothing. `--report DIR` writes a manifest a declaration can cite;
it binds a revision only when the tree is clean.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import platform
import re
import shutil
import subprocess
import sys
import time
from dataclasses import dataclass, field
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PY = sys.executable
DOC_TESTS = (
    "law", "thesis", "program", "records", "claims", "links", "core_law", "vocabulary",
    "spec_fences",
)
DOC_READERS = {"site/src/content/docs/reference/cli.md": ("wzi", "cli")}
MERGE_ONLY_TESTS = {
    "native_agreement": (
        "every_corpus_program_compiles_natively",
        "every_corpus_program_runs_natively_like_the_vm",
    ),
    "core_oracle": (
        "ordinary_calls_match_an_independent_core_reference",
        "loops_and_calls_between_generated_functions_match_an_independent_core_reference",
        "loops_and_calls_between_generated_functions_match_the_core_reference_natively",
    ),
}
FIXTURE_INCLUDE = re.compile(r'include_(?:str|bytes)!\s*\(\s*"([^"]+)"')
DOC_PREFIXES = (
    "docs/", "site/", "skills/", "examples/site/expected/",
    "scripts/generate_agent_reference.mjs",
)
DOC_FILES = ("README.md", "STATUS.md")
SITE_ENV = {"BASE_PATH": "/", "SITE_PUBLIC": "0", "SITE_URL": "https://wizzylang.org"}
LANE_FILES = ("ROADMAP.md", "docs/lanes.md")
AUDIT_HARNESS = "evals/leetcode/harness"

SCRIPT_TESTS = (PY, "-m", "unittest", "discover", "-s", "scripts", "-p", "test_*.py")
RESTORE_EVIDENCE = (PY, "scripts/restore_evidence.py")
AUDIT_TESTS = (PY, "-m", "unittest", "discover", "-s", AUDIT_HARNESS, "-p", "test_*.py")
LANE_CHECK = (PY, "scripts/lanes.py", "--check")
AGENT_REFERENCE_CHECK = ("node", "scripts/generate_agent_reference.mjs", "--check")
FULL_TEST = ("cargo", "test", "--locked")
SITE_INSTALL = ("pnpm", "--dir", "site", "install", "--frozen-lockfile")
RELEASE_WZI = ("cargo", "build", "--release", "--locked", "-p", "wzi")
EXAMPLES_VERIFY = ("pnpm", "--dir", "site", "examples:verify")
SITE = (
    SITE_INSTALL,
    RELEASE_WZI,
    EXAMPLES_VERIFY,
    ("pnpm", "--dir", "site", "format:check"),
    ("pnpm", "--dir", "site", "check"),
    ("pnpm", "--dir", "site", "build"),
    ("pnpm", "--dir", "site", "links:internal"),
    (
        "pnpm", "--dir", "site", "dlx", "wrangler@4.129.0", "deploy", "--dry-run",
        "--config", "site/wrangler.jsonc",
    ),
)
MERGE = (
    SITE_INSTALL,
    ("cargo", "fmt", "--all", "--", "--check"),
    ("cargo", "clippy", "--all-targets", "--locked", "--", "-D", "warnings"),
    (
        "cargo", "clippy", "--all-targets", "--features", "stack-profile", "--locked",
        "--", "-D", "warnings",
    ),
    (
        "cargo", "clippy", "-p", "wizc", "--target", "wasm32-unknown-unknown", "--locked",
        "--", "-D", "warnings",
    ),
    FULL_TEST,
    SCRIPT_TESTS,
    RESTORE_EVIDENCE,
    AUDIT_TESTS,
    LANE_CHECK,
    AGENT_REFERENCE_CHECK,
    RELEASE_WZI,
    EXAMPLES_VERIFY,
    ("pnpm", "--dir", "site", "check"),
)


class CheckError(Exception):
    """The repository state could not be read."""


@dataclass
class Scope:
    clippy: bool = False
    whole_lib: bool = False
    lib: set[str] = field(default_factory=set)
    bins: bool = False
    all_tests: bool = False
    tests: set[str] = field(default_factory=set)


def git(root: Path, *args: str) -> bytes:
    done = subprocess.run(["git", *args], cwd=root, capture_output=True)
    if done.returncode != 0:
        raise CheckError(f"git {' '.join(args)}: {done.stderr.decode(errors='replace').strip()}")
    return done.stdout


def changed_paths(root: Path, base: str, *, untracked: bool = True) -> list[str]:
    diff = git(root, "diff", "--name-only", "--no-renames", "-z", base).split(b"\0")
    new = git(root, "ls-files", "--others", "--exclude-standard", "-z").split(b"\0")
    return sorted({path.decode() for path in diff + (new if untracked else []) if path})


def default_base(root: Path) -> str:
    return git(root, "merge-base", "HEAD", "main").decode().strip()


def module_of(parts: list[str]) -> str | None:
    """The Rust module path of a source file under `src/`, or None for the crate root."""
    if not parts[-1].endswith(".rs"):
        return None
    names = [*parts[:-1], parts[-1][:-3]]
    if names in (["lib"], ["main"]):
        return None
    return "::".join(names)


def fixture_targets(crate: Path, fixture: Path) -> set[str] | None:
    """The integration targets that include a fixture, or None when a shared helper does."""
    tests = crate / "tests"
    targets: set[str] = set()
    for source in tests.rglob("*.rs"):
        relative = source.relative_to(tests)
        if relative.parts[0] == "fixtures":
            continue
        text = source.read_text(encoding="utf-8", errors="replace")
        for included in FIXTURE_INCLUDE.findall(text):
            if Path(os.path.normpath(source.parent / included.replace("\\", "/"))) != fixture:
                continue
            owner = relative.parts[0].removesuffix(".rs")
            if len(relative.parts) > 1 and not (
                (tests / f"{owner}.rs").exists() or (tests / owner / "main.rs").exists()
            ):
                return None
            targets.add(owner)
    return targets or None


def skip_args(tests: list[str]) -> tuple[str, ...]:
    if not tests:
        return ()
    return ("--", *(arg for test in tests for arg in ("--skip", test)), "--exact")


def commit_plan(paths: list[str], root: Path) -> list[tuple[str, ...]]:
    crates: dict[str, Scope] = {}
    rust = workspace = docs = lanes = audit = False
    scripts: set[str] = set()
    for path in paths:
        parts = path.split("/")
        if path in ("Cargo.toml", "Cargo.lock"):
            rust = workspace = True
        elif parts[0] == "crates" and len(parts) > 2 and not path.endswith(".md"):
            crate = root / "crates" / parts[1]
            if not crate.exists():
                continue
            rust = True
            scope = crates.setdefault(parts[1], Scope())
            scope.clippy = True
            if parts[2] == "src":
                module = module_of(parts[3:])
                if not (crate / "src" / "lib.rs").exists():
                    scope.bins = True
                elif module is None:
                    scope.whole_lib = True
                else:
                    scope.lib.add(module)
            elif parts[2] == "tests" and len(parts) == 4 and path.endswith(".rs"):
                if (root / path).exists():
                    scope.tests.add(parts[3][:-3])
            elif parts[2] == "tests" and parts[3] == "fixtures":
                found = fixture_targets(crate, root / path) if (root / path).exists() else set()
                if found is None:
                    scope.all_tests = True
                else:
                    scope.tests.update(found)
            elif parts[2] == "tests" and (crate / "tests" / parts[3] / "main.rs").exists():
                scope.tests.add(parts[3])
            elif parts[2] == "tests":
                scope.all_tests = True
            elif parts[2] in ("Cargo.toml", "build.rs"):
                scope.whole_lib = (crate / "src" / "lib.rs").exists()
                scope.bins = not scope.whole_lib
        elif parts[0] == "examples":
            crates.setdefault("wizc", Scope()).tests.add("corpus")
        elif parts[:2] == ["evals", "leetcode"]:
            audit = True
            crates.setdefault("wizc", Scope()).tests.add("leetcode")
        elif parts[0] == "scripts" and path.endswith(".py"):
            name = parts[-1]
            test = name if name.startswith("test_") else f"test_{name}"
            if (root / "scripts" / test).exists():
                scripts.add(test)
        if parts[0] == "docs" or path in DOC_FILES:
            docs = True
        if path in LANE_FILES:
            lanes = True
    if docs:
        crates.setdefault("wizc", Scope()).tests.update(DOC_TESTS)

    plan: list[tuple[str, ...]] = []
    if rust:
        plan.append(("cargo", "fmt", "--all", "--", "--check"))
    if workspace:
        plan.append(("cargo", "clippy", "--all-targets", "--locked", "--", "-D", "warnings"))
    for name, scope in sorted(crates.items()):
        if scope.clippy and not workspace:
            plan.append(
                ("cargo", "clippy", "-p", name, "--all-targets", "--locked", "--", "-D", "warnings")
            )
    for name, scope in sorted(crates.items()):
        if scope.whole_lib:
            plan.append(("cargo", "test", "-p", name, "--lib", "--locked"))
        elif scope.lib:
            plan.append(("cargo", "test", "-p", name, "--lib", "--locked", "--", *sorted(scope.lib)))
        if scope.bins:
            plan.append(("cargo", "test", "-p", name, "--bins", "--locked"))
        if scope.all_tests:
            skipped = [test for tests in MERGE_ONLY_TESTS.values() for test in tests]
            plan.append(("cargo", "test", "-p", name, "--tests", "--locked", *skip_args(skipped)))
        elif scope.tests:
            targets = [arg for test in sorted(scope.tests) for arg in ("--test", test)]
            skipped = [test for target in sorted(scope.tests) for test in MERGE_ONLY_TESTS.get(target, ())]
            plan.append(("cargo", "test", "-p", name, "--locked", *targets, *skip_args(skipped)))
    for test in sorted(scripts):
        plan.append((PY, "-m", "unittest", "discover", "-s", "scripts", "-p", test))
    if audit:
        plan.append(AUDIT_TESTS)
    if lanes:
        plan.append((PY, "scripts/lanes.py", "--check"))
    return plan


def merge_plan(paths: list[str]) -> list[tuple[str, ...]]:
    """The plan of every class a candidate touches; a path no class names, or no path at all, is source."""
    source = not paths
    documents = False
    for path in paths:
        if path.startswith(DOC_PREFIXES) or (path.endswith(".md") and "/fixtures/" not in path):
            documents = True
        elif not (
            path.startswith(".github/workflows/")
            or (path.startswith("scripts/") and path.endswith(".py"))
        ):
            source = True
    plan: list[tuple[str, ...]] = list(MERGE) if source else []
    if documents:
        if not source:
            targets = [arg for test in DOC_TESTS for arg in ("--test", test)]
            plan.append(("cargo", "test", "-p", "wizc", "--locked", *targets))
            for crate, test in sorted({DOC_READERS[path] for path in paths if path in DOC_READERS}):
                plan.append(("cargo", "test", "-p", crate, "--locked", "--test", test))
        plan.extend(SITE)
    plan.extend((SCRIPT_TESTS, LANE_CHECK, AGENT_REFERENCE_CHECK))
    return list(dict.fromkeys(plan))


def candidate(tier: str, root: Path, base: str) -> tuple[list[tuple[str, ...]], dict]:
    """The plan a tier runs from a base, and what its report says about that scope."""
    base = git(root, "rev-parse", base).decode().strip()
    merging = tier == "merge"
    paths = changed_paths(root, base, untracked=not merging)
    plan = merge_plan(paths) if merging else commit_plan(paths, root)
    scope = {"base": base, "changed_paths": paths}
    if merging and FULL_TEST not in plan:
        scope["kind"] = "merge-scoped"
    return plan, scope


def tree_state(root: Path) -> str:
    """A digest of the exact working tree: HEAD's tree, the diff from it, and new files."""
    digest = hashlib.sha256(git(root, "rev-parse", "HEAD^{tree}"))
    digest.update(git(root, "diff", "HEAD", "--binary"))
    for name in sorted(git(root, "ls-files", "--others", "--exclude-standard", "-z").split(b"\0")):
        if name:
            digest.update(name + b"\0" + hashlib.sha256((root / name.decode()).read_bytes()).digest())
    return digest.hexdigest()


def clean_revision(root: Path) -> str | None:
    if git(root, "status", "--porcelain"):
        return None
    return git(root, "rev-parse", "HEAD").decode().strip()


def run_command(argv: tuple[str, ...], root: Path) -> int:
    resolved = shutil.which(argv[0]) or argv[0]
    return subprocess.run([resolved, *argv[1:]], cwd=root, env={**os.environ, **SITE_ENV}).returncode


def execute(
    tier: str,
    plan: list[tuple[str, ...]],
    root: Path,
    *,
    force: bool = False,
    keep_going: bool = False,
    report: Path | None = None,
    scope: dict | None = None,
    run=run_command,
) -> int:
    state = tree_state(root)
    key = hashlib.sha256(json.dumps([tier, state, plan]).encode()).hexdigest()
    stamp = root / "target" / "check-stamps" / f"{key}.json"
    if not plan:
        print(f"{tier}: nothing to check")
        return 0
    if stamp.exists() and not force and report is None:
        print(f"{tier}: already passed at this tree state; nothing to run")
        return 0
    revision = clean_revision(root)
    results = []
    status = "pass"
    for argv in plan:
        print(f"$ {' '.join(argv)}", flush=True)
        started = time.monotonic()
        try:
            code = run(argv, root)
        except KeyboardInterrupt:
            print(f"{tier}: interrupted; nothing stamped", file=sys.stderr)
            return 130
        results.append(
            {"argv": list(argv), "exit": code, "seconds": round(time.monotonic() - started, 1)}
        )
        if code != 0:
            status = "fail"
            print(f"{tier}: failed ({code}): {' '.join(argv)}", file=sys.stderr)
            if not keep_going:
                break
    if report is not None:
        report.mkdir(parents=True, exist_ok=True)
        manifest = {
            "kind": tier,
            "revision": revision,
            "tree_state": state,
            "status": status,
            "host": platform.platform(),
            **(scope or {}),
            "commands": results,
            "files": {},
        }
        with open(report / "manifest.json", "w", encoding="utf-8", newline="\n") as out:
            out.write(json.dumps(manifest, indent=2) + "\n")
    if status != "pass":
        return 1
    stamp.parent.mkdir(parents=True, exist_ok=True)
    stamp.write_text(json.dumps({"tier": tier, "plan": plan}), encoding="utf-8")
    print(f"{tier}: pass ({len(plan)} checks)")
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--tier", choices=("commit", "merge"), default="commit")
    parser.add_argument("--base", help="compare against this ref (default: merge-base with main)")
    parser.add_argument("--dry-run", action="store_true", help="print the checks, run nothing")
    parser.add_argument("--force", action="store_true", help="run even if already stamped")
    parser.add_argument("--keep-going", action="store_true", help="run every check after a failure")
    parser.add_argument("--report", type=Path, help="write a manifest.json into this directory")
    args = parser.parse_args(argv)
    try:
        plan, scope = candidate(args.tier, ROOT, args.base or default_base(ROOT))
        if args.dry_run:
            for argv in plan:
                print(" ".join(argv))
            return 0
        return execute(
            args.tier,
            plan,
            ROOT,
            force=args.force,
            keep_going=args.keep_going,
            report=args.report,
            scope=scope,
        )
    except CheckError as error:
        print(error, file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
