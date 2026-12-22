#!/usr/bin/env python3

import argparse
import shlex
import shutil
from pathlib import Path

from languages import LANGUAGES, installation, load_tasks, prompt


HERE = Path(__file__).resolve().parent
SHIM = """#!/bin/sh
{when}(cd {attempt} || exit 2
 set -- *
 [ -e "$1" ] || exit 0
 tar -cf {turns}/"$(date +%s%N)".tar --exclude='*/.*' --exclude=target --exclude=node_modules --exclude=venv "$@"
 [ $? -lt 2 ]) || {{ echo "the wrapper cannot save this turn" >&2; exit 1; }}
exec {tool} "$@"
"""


def pose(task: dict, language: str, root: Path) -> None:
    details = LANGUAGES[language]
    attempt = root / language / task["id"]
    posed = root / "posed" / language / task["id"]
    attempt.mkdir(parents=True)
    (posed / "turns").mkdir(parents=True)
    (posed / "bin").mkdir()
    (posed / "prompt.txt").write_text(prompt(task, language), encoding="utf-8", newline="\n")
    if task["command"] == "run":
        for name, text in details["scaffold"].items():
            (attempt / name).write_text(text, encoding="utf-8", newline="\n")
    if language == "typescript":
        (attempt / "node_modules").symlink_to(installation("tsc"))
    for tool, subcommands in details["tools"].items():
        found = shutil.which(tool)
        if found is None:
            raise SystemExit(f"{tool} is not on the path")
        when = f'case "$1" in {"|".join(subcommands)}) ;; *) exec {shlex.quote(found)} "$@" ;; esac\n' if subcommands else ""
        shim = posed / "bin" / tool
        shim.write_text(SHIM.format(when=when, attempt=shlex.quote(str(attempt)), turns=shlex.quote(str(posed / "turns")),
                                    tool=shlex.quote(found)), encoding="utf-8", newline="\n")
        shim.chmod(0o755)


def main() -> None:
    parser = argparse.ArgumentParser(description="lay out one agent session per task and language, for one host and model")
    parser.add_argument("root", type=Path, help="new directory outside the repository")
    arguments = parser.parse_args()
    root = arguments.root.resolve()
    if HERE.parent.parent in (root, *root.parents):
        parser.error("the sessions must be outside the repository, whose solutions they must not see")
    if root.exists():
        parser.error(f"{root} exists: every round of sessions starts from a new directory")
    tasks = load_tasks(HERE / "tasks")
    for language in LANGUAGES:
        for task in tasks:
            pose(task, language, root)
    print(f"{len(LANGUAGES) * len(tasks)} sessions posed under {root}")


if __name__ == "__main__":
    main()
