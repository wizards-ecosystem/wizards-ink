"""Restore the audit harness's JSON from the evidence tag (ADR-0174).

The restored paths are ignored, so the tree stays clean. A tag that cannot be fetched is a
failure, never a skip: CI and the merge tier run this before the harness tests.
"""

from __future__ import annotations

import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "evals" / "leetcode" / "harness"))

import retained  # noqa: E402

TAG = "evidence-2026-11-08"
PATHS = (
    ":(glob)evals/leetcode/results/**/*.json",
    ":(glob)evals/leetcode/comparisons/*/*.json",
)
ATTEMPTS = 6
PAUSE_SECONDS = 15


def git(root: Path, *args: str) -> subprocess.CompletedProcess:
    return subprocess.run(["git", *args], cwd=root, capture_output=True, text=True)


def fetch_tag(root: Path) -> str | None:
    """Fetch the tag unless it is here already; the last error, or None once it is."""
    if git(root, "rev-parse", "--verify", "--quiet", f"refs/tags/{TAG}^{{commit}}").returncode == 0:
        return None
    shallow = git(root, "rev-parse", "--is-shallow-repository").stdout.strip() == "true"
    depth = ["--depth=1"] if shallow else []
    error = None
    for attempt in range(ATTEMPTS):
        if attempt:
            time.sleep(PAUSE_SECONDS)
        done = git(root, "fetch", "--no-tags", *depth, "origin", f"+refs/tags/{TAG}:refs/tags/{TAG}")
        if done.returncode == 0:
            return None
        error = done.stderr.strip()
    return error


def restore(root: Path = ROOT) -> int:
    error = fetch_tag(root)
    if error is not None:
        print(f"could not fetch {TAG} after {ATTEMPTS} attempts: {error}", file=sys.stderr)
        return 1
    done = git(root, "restore", f"--source={TAG}", "--", *PATHS)
    if done.returncode != 0:
        print(f"could not restore from {TAG}: {done.stderr.strip()}", file=sys.stderr)
        return 1
    if not retained.present(root / "evals" / "leetcode"):
        print(f"{TAG} lacks the data the harness tests read", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(restore())
