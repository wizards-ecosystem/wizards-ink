#!/usr/bin/env python3

import argparse
import shlex
import shutil
from pathlib import Path

from languages import LANGUAGES, installation, load_tasks, prompt


HERE = Path(__file__).resolve().parent
SESSION = "/tmp/session"
SHIM = """#!/bin/sh
{when}(cd {session}/work || exit 2
 set -- *
 [ -e "$1" ] || exit 0
 tar -cf {session}/turns/"$(date +%s%N)".tar --exclude='*/.*' --exclude=target --exclude=node_modules --exclude=venv "$@"
 [ $? -lt 2 ]) || {{ echo "the wrapper cannot save this turn" >&2; exit 1; }}
exec {tool} "$@"
"""
COUNTED = """counted=
for argument; do
  case "$argument" in -c|-e|-p|-|*/npm|*/npx) break ;; {counted}) counted=1; break ;; esac
done
[ "$counted" ] || exec {tool} "$@"
"""


def visible(tool: str, hidden: list[Path]) -> str:
    found = shutil.which(tool)
    if found is None:
        raise SystemExit(f"{tool} is not on the path")
    for path in (Path(found).absolute(), Path(found).resolve()):
        if any(path.is_relative_to(place) for place in hidden):
            raise SystemExit(f"{tool} is {path}, which is hidden from the sessions: install it elsewhere")
    return found


def wrap(tool: str, found: str, turns: dict, folder: Path) -> None:
    real = shlex.quote(found)
    when = ""
    if "refused" in turns:
        when += f'case "$1" in {turns["refused"]}) echo "{tool} $1 is not offered in this session" >&2; exit 1 ;; esac\n'
    if "quiet" in turns:
        when += f'case "$1" in {turns["quiet"]}) exec {real} "$@" ;; esac\n'
    if "counted" in turns:
        when += COUNTED.format(counted=turns["counted"], tool=real)
    shim = folder / tool
    shim.write_text(SHIM.format(when=when, session=SESSION, tool=real), encoding="utf-8", newline="\n")
    shim.chmod(0o755)


def pose(task: dict, language: str, posed: Path) -> None:
    start = posed / "start"
    start.mkdir(parents=True)
    (posed / "prompt.txt").write_text(prompt(task, language), encoding="utf-8", newline="\n")
    if task["command"] == "run":
        for name, text in LANGUAGES[language]["scaffold"].items():
            (start / name).write_text(text, encoding="utf-8", newline="\n")
    if language == "typescript":
        # npm and npx look for tsc here before they look on the path.
        (start / "node_modules/.bin").mkdir(parents=True)
        (start / "node_modules/.bin/tsc").symlink_to(f"{SESSION}/bin/tsc")
        (start / "node_modules/@types").symlink_to(installation("tsc") / "@types")


def main() -> None:
    parser = argparse.ArgumentParser(description="lay out one agent session per task and language, for one host and model")
    parser.add_argument("round", type=Path, help="new directory outside the repository, in a folder that holds only rounds")
    arguments = parser.parse_args()
    root = arguments.round.resolve()
    if HERE.parent.parent in (root, *root.parents):
        parser.error("the sessions must be outside the repository, whose solutions they must not see")
    if root.exists():
        parser.error(f"{root} exists: every round of sessions starts from a new directory")
    found = {tool: visible(tool, [HERE.parent.parent, root.parent]) for details in LANGUAGES.values() for tool in details["tools"]}
    tasks = load_tasks(HERE / "tasks")
    for language, details in LANGUAGES.items():
        folder = root / "posed/bin" / language
        folder.mkdir(parents=True)
        for tool, turns in details["tools"].items():
            wrap(tool, found[tool], turns, folder)
        if language == "python":
            (folder / "python").symlink_to("python3")
        for task in tasks:
            pose(task, language, root / "posed" / language / task["id"])
    names = list(LANGUAGES)
    order = [f"{names[(index + turn) % len(names)]}/{task['id']}" for index, task in enumerate(tasks) for turn in range(len(names))]
    (root / "posed/sessions.txt").write_text("\n".join(order) + "\n", encoding="utf-8", newline="\n")
    print(f"{len(order)} sessions posed under {root}")


if __name__ == "__main__":
    main()
