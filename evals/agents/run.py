#!/usr/bin/env python3

import argparse
import json
import shlex
import shutil
import subprocess
import tempfile
from pathlib import Path


HERE = Path(__file__).resolve().parent
TIMEOUT_SECONDS = 120
DEFAULTS = {"command": "run", "entry": "main.wzi", "files": {}, "stdin": "", "args": [], "exit": 0}


def execute(wzi: list[str], arguments: list[str], cwd: Path, stdin: str = "") -> tuple[int | None, str, str]:
    try:
        done = subprocess.run(wzi + arguments, cwd=cwd, input=stdin.encode(), capture_output=True,
                              timeout=TIMEOUT_SECONDS)
    except subprocess.TimeoutExpired:
        return None, "", f"timed out after {TIMEOUT_SECONDS}s"
    return done.returncode, done.stdout.decode(errors="replace"), done.stderr.decode(errors="replace")


def repair_turns(attempt: Path) -> int | None:
    log = attempt / "checks.log"
    if not log.is_file():
        return None
    codes = log.read_text(encoding="utf-8").split()
    return codes.index("0") if "0" in codes else None


def package_root(work: Path) -> Path:
    nested = [manifest.parent for manifest in work.glob("*/wzi.toml")]
    return nested[0] if not (work / "wzi.toml").exists() and len(nested) == 1 else work


def grade(task: dict, attempt: Path, wzi: list[str]) -> dict:
    if not attempt.is_dir():
        return {"passed": False, "stage": "missing", "detail": "no attempt directory"}
    entry = [task["entry"]] if task["entry"] else []
    with tempfile.TemporaryDirectory() as temporary:
        work = Path(temporary) / "work"
        shutil.copytree(attempt, work, ignore=shutil.ignore_patterns("checks.log"))
        if not task["entry"]:
            work = package_root(work)
        for name, text in task["files"].items():
            target = work / name
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text(text, encoding="utf-8", newline="\n")
        code, out, err = execute(wzi, ["check", "--deny-warnings"] + entry, work)
        if code != 0:
            return {"passed": False, "stage": "check", "detail": (out + err).strip()}
        if task["command"] == "test":
            code, out, err = execute(wzi, ["test"] + entry, work)
            return {"passed": code == 0, "stage": "test", "detail": "" if code == 0 else (out + err).strip()}
        code, out, err = execute(wzi, ["run"] + entry + task["args"], work, task["stdin"])
        if code != task["exit"]:
            return {"passed": False, "stage": "run", "detail": f"exit {code}, expected {task['exit']}: {err.strip()}"}
        if out != task["stdout"]:
            return {"passed": False, "stage": "run", "detail": f"stdout {out!r}, expected {task['stdout']!r}"}
        return {"passed": True, "stage": "run", "detail": ""}


def load_tasks(directory: Path) -> list[dict]:
    tasks = [DEFAULTS | json.loads(path.read_text(encoding="utf-8")) | {"id": path.stem}
             for path in sorted(directory.glob("*.json"))]
    return [task for task in tasks if "waiting" not in task]


def main() -> None:
    parser = argparse.ArgumentParser(description="grade one agent's attempts at the Wizzy tasks with a real wzi")
    parser.add_argument("attempts", type=Path, help="directory with one subdirectory per task id")
    parser.add_argument("--out", required=True, type=Path, help="directory outside the repository for the result file")
    parser.add_argument("--wzi", default="wzi", help="command that runs wzi, such as 'bash $HOME/wzk-ink/wzi.sh'")
    parser.add_argument("--tasks", type=Path, default=HERE / "tasks")
    arguments = parser.parse_args()
    out = arguments.out.resolve()
    if HERE.parent.parent in (out, *out.parents):
        parser.error("--out must be outside the repository: evidence lives outside the tree")
    wzi = shlex.split(arguments.wzi)
    version = execute(wzi, ["--version"], Path.cwd())[1].strip()
    results = []
    for task in load_tasks(arguments.tasks):
        result = grade(task, arguments.attempts / task["id"], wzi) | {"id": task["id"]}
        result["repairTurns"] = repair_turns(arguments.attempts / task["id"])
        results.append(result)
        turns = "?" if result["repairTurns"] is None else result["repairTurns"]
        verdict = "passed" if result["passed"] else f"FAILED at {result['stage']}"
        print(f"{task['id']:<20} {verdict:<18} repair turns {turns}")
        if result["detail"]:
            print("    " + result["detail"].replace("\n", "\n    "))
    passed = sum(result["passed"] for result in results)
    turns = sum(result["repairTurns"] or 0 for result in results)
    unlogged = sum(result["repairTurns"] is None for result in results)
    print(f"{passed}/{len(results)} passed, {turns} repair turns, {unlogged} without a green check in checks.log ({version})")
    out.mkdir(parents=True, exist_ok=True)
    summary = {"wzi": version, "passed": passed, "total": len(results), "repairTurns": turns, "tasks": results}
    (out / f"{arguments.attempts.resolve().name}.json").write_text(
        json.dumps(summary, indent=2) + "\n", encoding="utf-8", newline="\n")


if __name__ == "__main__":
    main()
