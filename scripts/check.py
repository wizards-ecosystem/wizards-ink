"""Run the checks a change needs, at the tier it has reached (ADR-0148).

This file is the one definition of every check. A tier is a list of jobs and a job is a list
of steps. `commit` (the default) runs formatting, Clippy with warnings fatal and the workspace
tests, which include the fuzz crate's seed and regression replays. `merge` runs once, on the day's combined tree before
`main` moves to it (ADR-0150): every job below except the release-only ones, `identity`, which
compares what several hosts' `standalone` jobs wrote, and `published-site`, which retains the
snapshots the live site has published. The workflows in `.github/workflows` install toolchains and
run `--job <name>`; they check nothing of their own.

`--report DIR` writes a manifest a milestone record can cite; it binds a revision only when
the tree is clean.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import platform
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
from collections.abc import Callable
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
# Defaults for the site build; a caller that sets one, such as a promoted build, wins.
SITE_ENV = {"BASE_PATH": "/", "SITE_PUBLIC": "0", "SITE_URL": "https://wizzylang.org"}
OUT = ROOT / "target" / "check"
IDENTITIES = OUT / "identities"
EXE = ".exe" if os.name == "nt" else ""
WZI = ROOT / "target" / "release" / f"wzi{EXE}"
EXAMPLES = ("examples/v0.1", "examples/v0.2", "examples/v0.3")
PORTABLE = (
    "crates/wizc/tests/fixtures/embedded/programs/artifact/"
    "compiler_vm_and_detached_runtime_agree_on_the_scalar_contract-01.wzi"
)
PUBLISHED = ("wizrt", "wizir", "wizc", "wizrun", "wzi")
LICENCE_FILES = ("LICENSE-MIT", "LICENSE-APACHE", "NOTICE")
WRANGLER = "wrangler@4.129.0"

Step = tuple[str, ...] | Callable[[Path], str | None]

RELEASE_WZI = ("cargo", "build", "--release", "--locked", "-p", "wzi")


def patch(crate: str, root: Path) -> tuple[str, str]:
    return ("--config", f"patch.crates-io.{crate}.path='{(root / 'crates' / crate).as_posix()}'")


def run(argv: list[str], cwd: Path, env: dict[str, str] | None = None, **kwargs) -> subprocess.CompletedProcess:
    resolved = shutil.which(argv[0], path=(env or os.environ).get("PATH")) or argv[0]
    return subprocess.run([resolved, *argv[1:]], cwd=cwd, env=env, **kwargs)


def examples_check(root: Path) -> str | None:
    files = []
    for directory in EXAMPLES:
        found = sorted((root / directory).glob("*.wzi"))
        if not found:
            return f"{directory} holds no example"
        files.extend(found)
    for file in files:
        if run([str(WZI), "check", "--deny-warnings", str(file)], root).returncode:
            return f"{file.relative_to(root).as_posix()} does not check clean"
    if run([str(WZI), "fmt", "--check", *EXAMPLES], root).returncode:
        return "an example is not in canonical form"
    return None


def reproducible_artifact(root: Path) -> str | None:
    built = []
    for _ in range(2):
        with tempfile.TemporaryDirectory() as directory:
            source = Path(directory) / "main.wzi"
            output = Path(directory) / "program.wzb"
            shutil.copy(root / PORTABLE, source)
            if run([str(WZI), "build", str(source), "--output", str(output)], root).returncode:
                return "the portable artifact does not build"
            built.append(output.read_bytes())
    return None if built[0] == built[1] else "the portable artifact differs between clean directories"


def said(what: str, answer: subprocess.CompletedProcess) -> str:
    return f"{what} (exit {answer.returncode}):\n{answer.stdout}{answer.stderr}"


def standalone(root: Path) -> str | None:
    """A pinned package runs with only the `wzi` binary, from the registry and then from its cache alone."""
    with tempfile.TemporaryDirectory() as tools, tempfile.TemporaryDirectory() as scratch:
        shutil.copy(WZI, Path(tools) / WZI.name)
        work = Path(scratch)
        shutil.copytree(root / "crates/wizc/tests/fixtures/packages", work, dirs_exist_ok=True)
        app = work / "app"
        clean = {"PATH": tools, "HOME": scratch, "SystemRoot": os.environ.get("SystemRoot", "")}

        def wzi(*args: str) -> subprocess.CompletedProcess:
            return run(["wzi", *args], app, clean, capture_output=True, text=True)

        identities = []
        for step, flags in (("from its registry", ()), ("from its cache alone", ("--offline",))):
            ran = wzi(*flags, "run")
            if ran.returncode or ran.stdout != "total 22\n":
                return said(f"the package does not run {step}", ran)
            answer = wzi(*flags, "capabilities", "--json")
            if answer.returncode:
                return said(f"capabilities fail {step}", answer)
            identities.append(json.loads(answer.stdout)["dependencies"]["identity"])
            if not flags:
                (work / "registry").rename(work / "registry.away")
        shutil.rmtree(app / ".wzi")
        empty = wzi("--offline", "run")
        if empty.returncode == 0:
            return said("an empty cache built offline", empty)
        (work / "registry.away").rename(work / "registry")
        back = wzi("run")
        if back.returncode:
            return said("the package does not run once its registry is back", back)
        answer = wzi("capabilities", "--json")
        if answer.returncode:
            return said("capabilities fail once the registry is back", answer)
        identities.append(json.loads(answer.stdout)["dependencies"]["identity"])
    if len(set(identities)) != 1:
        return f"the program identity moved: {identities}"
    IDENTITIES.mkdir(parents=True, exist_ok=True)
    (IDENTITIES / f"{platform.system().lower()}.txt").write_text(identities[0] + "\n", encoding="utf-8")
    return None


def identity(root: Path) -> str | None:
    """Every host's `standalone` job printed the same program identity; one host shows nothing about the others."""
    seen = {path.read_text(encoding="utf-8").strip() for path in IDENTITIES.rglob("*.txt")}
    hosts = len(list(IDENTITIES.rglob("*.txt")))
    if hosts < 2:
        return f"{hosts} host identity found: a cross-host comparison needs two"
    return None if len(seen) == 1 else f"the hosts printed different identities: {sorted(seen)}"


def licence_texts(root: Path) -> str | None:
    """Each published crate's archive carries the licence texts; an absent NOTICE is a weaker licence under Apache-2.0 4(d)."""
    metadata = run(
        ["cargo", "metadata", "--no-deps", "--locked", "--format-version", "1"],
        root,
        capture_output=True,
        text=True,
    )
    if metadata.returncode:
        return "cargo metadata failed"
    versions = {package["name"]: package["version"] for package in json.loads(metadata.stdout)["packages"]}
    for crate in PUBLISHED:
        name = f"{crate}-{versions[crate]}"
        with tarfile.open(root / "target" / "package" / f"{name}.crate") as archive:
            for text in LICENCE_FILES:
                member = archive.extractfile(f"{name}/{text}")
                if member is None or member.read() != (root / text).read_bytes():
                    return f"{name}.crate does not carry {text} as the repository has it"
    return None


def wrangler_dry_run(root: Path) -> str | None:
    if run(["npx", "--yes", WRANGLER, "deploy", "--dry-run"], root / "site", {**SITE_ENV, **os.environ}).returncode:
        return "the Worker static asset bundle does not validate"
    return None


JOBS: dict[str, tuple[Step, ...]] = {
    "format": (
        ("cargo", "fmt", "--all", "--check"),
    ),
    "lint": (("cargo", "clippy", "--locked", "--workspace", "--all-targets", "--", "-D", "warnings"),),
    "test": (
        ("cargo", "test", "--locked", "--workspace", "--no-fail-fast"),
    ),
    "rehearsal-level": (
        ("cargo", "test", "--locked", "-p", "wizc", "--test", "corpus", "--features", "rehearsal-level", "--no-fail-fast"),
        ("cargo", "test", "--locked", "-p", "wzi", "--features", "rehearsal-level", "--no-fail-fast"),
    ),
    "actionlint": (("actionlint",),),
    "wasm": (
        ("cargo", "clippy", "-p", "wizc", "--target", "wasm32-unknown-unknown", "--locked", "--", "-D", "warnings"),
    ),
    "portable-runtime": (
        ("cargo", "check", "-p", "wizrt", "-p", "wizrt-target-witness", "--target", "x86_64-unknown-none", "--locked"),
        ("cargo", "check", "--workspace", "--target", "x86_64-pc-windows-msvc", "--locked"),
    ),
    "seam": ((sys.executable, "scripts/os_handoff_gate.py"),),
    "corpus": (RELEASE_WZI, examples_check, reproducible_artifact),
    "standalone": (RELEASE_WZI, standalone),
    "package": (
        ("cargo", "package", "-p", "wizrt", "--locked"),
        ("cargo", "package", "-p", "wizir", "--locked"),
        ("cargo", "package", "-p", "wizc", "--locked", *patch("wizir", ROOT), *patch("wizrt", ROOT)),
        ("cargo", "package", "-p", "wizrun", "--locked", *patch("wizrt", ROOT)),
        (
            "cargo", "package", "-p", "wzi", "--locked",
            *patch("wizc", ROOT), *patch("wizir", ROOT), *patch("wizrt", ROOT),
        ),
        licence_texts,
    ),
    "security": (
        ("cargo", "audit", "--deny", "warnings"),
    ),
    "site": (
        RELEASE_WZI,
        ("pnpm", "--dir", "site", "install", "--frozen-lockfile"),
        ("pnpm", "--dir", "site", "format:check"),
        ("pnpm", "--dir", "site", "check"),
        ("pnpm", "--dir", "site", "build"),
        ("pnpm", "--dir", "site", "examples:verify"),
        ("pnpm", "--dir", "editors/vscode", "install", "--frozen-lockfile"),
        ("pnpm", "--dir", "editors/vscode", "check"),
        wrangler_dry_run,
    ),
    "identity": (identity,),
    "published-site": (
        ("pnpm", "--dir", "site", "docs:snapshots:retain", "--", "--origin", SITE_ENV["SITE_URL"]),
        ("pnpm", "--dir", "site", "docs:machine:check"),
        wrangler_dry_run,
    ),
}
# What only a release can run: several hosts' identities, and the snapshots the live site has published.
RELEASE_ONLY = ("identity", "published-site")
TIERS = {
    "commit": ("format", "lint", "test"),
    "merge": tuple(name for name in JOBS if name not in RELEASE_ONLY),
}


class CheckError(Exception):
    """The repository state could not be read."""


def git(root: Path, *args: str) -> bytes:
    done = subprocess.run(["git", *args], cwd=root, capture_output=True)
    if done.returncode != 0:
        raise CheckError(f"git {' '.join(args)}: {done.stderr.decode(errors='replace').strip()}")
    return done.stdout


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


def shown(step: Step) -> str:
    return " ".join(step) if isinstance(step, tuple) else step.__name__


def run_step(step: Step, root: Path) -> int:
    if isinstance(step, tuple):
        return run(list(step), root, {**SITE_ENV, **os.environ}).returncode
    failure = step(root)
    if failure is None:
        return 0
    print(f"{step.__name__}: {failure}", file=sys.stderr)
    return 1


def execute(
    label: str,
    plan: tuple[Step, ...],
    root: Path,
    *,
    keep_going: bool = False,
    report: Path | None = None,
) -> int:
    revision = clean_revision(root) if report else None
    results = []
    status = "pass"
    for step in plan:
        print(f"$ {shown(step)}", flush=True)
        started = time.monotonic()
        try:
            code = run_step(step, root)
        except KeyboardInterrupt:
            print(f"{label}: interrupted", file=sys.stderr)
            return 130
        results.append(
            {"argv": list(step) if isinstance(step, tuple) else [shown(step)], "exit": code, "seconds": round(time.monotonic() - started, 1)}
        )
        if code != 0:
            status = "fail"
            print(f"{label}: failed ({code}): {shown(step)}", file=sys.stderr)
            if not keep_going:
                break
    if report is not None:
        report.mkdir(parents=True, exist_ok=True)
        manifest = {
            "kind": label,
            "revision": revision,
            "tree_state": tree_state(root),
            "status": status,
            "host": platform.platform(),
            "commands": results,
        }
        with open(report / "manifest.json", "w", encoding="utf-8", newline="\n") as out:
            out.write(json.dumps(manifest, indent=2) + "\n")
    if status != "pass":
        return 1
    print(f"{label}: pass ({len(plan)} checks)")
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    chosen = parser.add_mutually_exclusive_group()
    chosen.add_argument("--tier", choices=tuple(TIERS), default="commit")
    chosen.add_argument("--job", choices=tuple(JOBS), action="append", help="run these jobs instead of a tier")
    parser.add_argument("--dry-run", action="store_true", help="print the checks, run nothing")
    parser.add_argument("--keep-going", action="store_true", help="run every check after a failure")
    parser.add_argument("--report", type=Path, help="write a manifest.json into this directory")
    args = parser.parse_args(argv)
    jobs = args.job or TIERS[args.tier]
    label = ",".join(args.job) if args.job else args.tier
    plan = tuple(step for job in jobs for step in JOBS[job])
    if args.dry_run:
        for step in plan:
            print(shown(step))
        return 0
    try:
        return execute(label, plan, ROOT, keep_going=args.keep_going, report=args.report)
    except CheckError as error:
        print(error, file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
