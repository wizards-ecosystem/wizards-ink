"""Run the checks a change needs, at the tier it has reached (ADR-0148).

`commit` (the default) runs formatting, Clippy with warnings fatal, and the workspace tests.
`merge` runs once, on the day's combined tree before `main` moves to it (ADR-0150): the
commit tier, then Clippy with the `stack-profile` feature and for WebAssembly, the release
`wzi` build, the fuzz crate's format check and seed tests (it is a workspace of its own), the platform seam's static check, and the site's install, format check, check and build. The WebAssembly Clippy pass needs the
`wasm32-unknown-unknown` target installed, which rustup does from `rust-toolchain.toml`.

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
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SITE_ENV = {"BASE_PATH": "/", "SITE_PUBLIC": "0", "SITE_URL": "https://wizzylang.org"}

COMMIT = (
    ("cargo", "fmt", "--all", "--check"),
    ("cargo", "clippy", "--locked", "--workspace", "--all-targets", "--", "-D", "warnings"),
    ("cargo", "test", "--locked", "--workspace", "--no-fail-fast"),
)
MERGE = (
    *COMMIT,
    (
        "cargo", "clippy", "--all-targets", "--features", "stack-profile", "--locked",
        "--", "-D", "warnings",
    ),
    (
        "cargo", "clippy", "-p", "wizc", "--target", "wasm32-unknown-unknown", "--locked",
        "--", "-D", "warnings",
    ),
    ("cargo", "build", "--release", "--locked", "-p", "wzi"),
    ("cargo", "fmt", "--manifest-path", "fuzz/Cargo.toml", "--all", "--check"),
    ("cargo", "test", "--manifest-path", "fuzz/Cargo.toml", "--locked"),
    (sys.executable, "scripts/os_handoff_gate.py"),
    ("pnpm", "--dir", "site", "install", "--frozen-lockfile"),
    ("pnpm", "--dir", "site", "format:check"),
    ("pnpm", "--dir", "site", "check"),
    ("pnpm", "--dir", "site", "build"),
)
TIERS = {"commit": COMMIT, "merge": MERGE}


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


def run_command(argv: tuple[str, ...], root: Path) -> int:
    resolved = shutil.which(argv[0]) or argv[0]
    return subprocess.run([resolved, *argv[1:]], cwd=root, env={**os.environ, **SITE_ENV}).returncode


def execute(
    tier: str,
    plan: tuple[tuple[str, ...], ...],
    root: Path,
    *,
    keep_going: bool = False,
    report: Path | None = None,
) -> int:
    revision = clean_revision(root) if report else None
    results = []
    status = "pass"
    for argv in plan:
        print(f"$ {' '.join(argv)}", flush=True)
        started = time.monotonic()
        try:
            code = run_command(argv, root)
        except KeyboardInterrupt:
            print(f"{tier}: interrupted", file=sys.stderr)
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
            "tree_state": tree_state(root),
            "status": status,
            "host": platform.platform(),
            "commands": results,
        }
        with open(report / "manifest.json", "w", encoding="utf-8", newline="\n") as out:
            out.write(json.dumps(manifest, indent=2) + "\n")
    if status != "pass":
        return 1
    print(f"{tier}: pass ({len(plan)} checks)")
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--tier", choices=tuple(TIERS), default="commit")
    parser.add_argument("--dry-run", action="store_true", help="print the checks, run nothing")
    parser.add_argument("--keep-going", action="store_true", help="run every check after a failure")
    parser.add_argument("--report", type=Path, help="write a manifest.json into this directory")
    args = parser.parse_args(argv)
    plan = TIERS[args.tier]
    if args.dry_run:
        for command in plan:
            print(" ".join(command))
        return 0
    try:
        return execute(args.tier, plan, ROOT, keep_going=args.keep_going, report=args.report)
    except CheckError as error:
        print(error, file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
