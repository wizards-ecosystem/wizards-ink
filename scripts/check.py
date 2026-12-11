"""Run the CI jobs by name: each job is a list of steps.

The workflows in `.github/workflows` install toolchains and run `--job <name>`; they check
nothing of their own. When each check runs is `scripts/verify.py`'s business.
"""

from __future__ import annotations

import argparse
import json
import os
import platform
import shutil
import subprocess
import sys
import tarfile
import tempfile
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
PUBLISHED = ("wizrt", "wizir", "wizexec", "wizcomp", "wizgen", "wizvm", "wizc", "wizrun", "wzi")
LICENCE_FILES = ("LICENSE-MIT", "LICENSE-APACHE", "NOTICE")
WRANGLER = "wrangler@4.129.0"

Step = tuple[str, ...] | Callable[[Path], str | None]

RELEASE_WZI = ("cargo", "build", "--release", "--locked", "-p", "wzi")
TEST = ("cargo", "test", "--locked", "--no-fail-fast", "--profile", "fuzz")
AGENT_REFERENCE = ("node", "scripts/generate_agent_reference.mjs", "--check")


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
            if run([str(WZI), "build", str(source), "--emit", "image", "--output", str(output)], root).returncode:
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
            ran = wzi("run", *flags)
            if ran.returncode or ran.stdout != "total 22\n":
                return said(f"the package does not run {step}", ran)
            answer = wzi("capabilities", "--json", *flags)
            if answer.returncode:
                return said(f"capabilities fail {step}", answer)
            identities.append(json.loads(answer.stdout)["dependencies"]["identity"])
            if not flags:
                (work / "registry").rename(work / "registry.away")
        shutil.rmtree(app / ".wzi")
        empty = wzi("run", "--offline")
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
    "lint": (
        ("cargo", "run", "--locked", "-p", "wizir-instructions", "--", "--check"),
        ("cargo", "clippy", "--locked", "--workspace", "--all-targets", "--", "-D", "warnings"),
    ),
    "test": (
        (*TEST, "--workspace"),
    ),
    "rehearsal-level": (
        (*TEST, "-p", "wizc", "--test", "corpus", "--features", "rehearsal-level"),
        (*TEST, "-p", "wzi", "--features", "rehearsal-level"),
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
        ("cargo", "package", "-p", "wizexec", "--locked", *patch("wizir", ROOT)),
        ("cargo", "package", "-p", "wizcomp", "--locked", *patch("wizir", ROOT), *patch("wizexec", ROOT)),
        ("cargo", "package", "-p", "wizgen", "--locked", *patch("wizir", ROOT), *patch("wizexec", ROOT)),
        (
            "cargo", "package", "-p", "wizvm", "--locked",
            *patch("wizir", ROOT), *patch("wizexec", ROOT), *patch("wizcomp", ROOT),
        ),
        (
            "cargo", "package", "-p", "wizc", "--locked",
            *patch("wizir", ROOT), *patch("wizrt", ROOT), *patch("wizexec", ROOT),
            *patch("wizcomp", ROOT), *patch("wizgen", ROOT), *patch("wizvm", ROOT),
        ),
        ("cargo", "package", "-p", "wizrun", "--locked", *patch("wizrt", ROOT)),
        (
            "cargo", "package", "-p", "wzi", "--locked",
            *patch("wizc", ROOT), *patch("wizir", ROOT), *patch("wizrt", ROOT), *patch("wizexec", ROOT),
            *patch("wizcomp", ROOT), *patch("wizgen", ROOT), *patch("wizvm", ROOT),
        ),
        licence_texts,
    ),
    "security": (
        ("cargo", "audit", "--deny", "warnings"),
    ),
    "site": (
        AGENT_REFERENCE,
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


def execute(label: str, plan: tuple[Step, ...], root: Path, *, keep_going: bool = False) -> int:
    failed = 0
    for step in plan:
        print(f"$ {shown(step)}", flush=True)
        try:
            code = run_step(step, root)
        except KeyboardInterrupt:
            print(f"{label}: interrupted", file=sys.stderr)
            return 130
        if code != 0:
            failed += 1
            print(f"{label}: failed ({code}): {shown(step)}", file=sys.stderr)
            if not keep_going:
                break
    if failed:
        return 1
    print(f"{label}: pass ({len(plan)} checks)")
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--job", choices=tuple(JOBS), action="append", required=True, help="repeatable")
    parser.add_argument("--dry-run", action="store_true", help="print the checks, run nothing")
    parser.add_argument("--keep-going", action="store_true", help="run every check after a failure")
    args = parser.parse_args(argv)
    plan = tuple(step for job in args.job for step in JOBS[job])
    if args.dry_run:
        for step in plan:
            print(shown(step))
        return 0
    return execute(",".join(args.job), plan, ROOT, keep_going=args.keep_going)


if __name__ == "__main__":
    sys.exit(main())
