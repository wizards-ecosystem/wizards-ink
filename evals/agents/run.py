#!/usr/bin/env python3

import argparse
import json
import platform
import subprocess
import tarfile
import tempfile
from pathlib import Path, PurePosixPath

from languages import LANGUAGES, installation, load_tasks, locate, named, variant, versions
from sandbox import ROOT, execute, reached


HERE = Path(__file__).resolve().parent
GENERATED = {"target", "node_modules", "venv"}
WRITTEN_BY_TOOLS = (".d.ts", "package-lock.json")
DETAIL_CHARACTERS = 4000


def tool_paths(tool: str) -> list[Path]:
    path = installation(tool)
    if tool == "wzi":
        library = path.parent.parent / "lib" / "wizzy"
        if (library / "toolchain.toml").is_file():
            return [path, path.with_name("wizfiles"), library]
    return [path]


class Grader:
    def __init__(self, language: str, cache: Path):
        self.name = language
        self.language = LANGUAGES[language]
        self.cache = cache
        self.versions = versions(language)
        self.installations = [path for tool in self.language["tools"] for path in tool_paths(tool)]
        self.runtime = [path for tool in self.language["runtime"] for path in tool_paths(tool)]
        folders = {str(locate(tool).parent): None for tool in self.language["tools"]}
        self.path = ":".join([*folders, "/usr/bin"])
        self.unavoidable: dict[str, set[str]] = {"run": set(), "test": set()}
        for command, files in self.language["empty"].items():
            task = {"command": command, "files": {"else": {}}, "evidence": {"else": []}, "stdin": "", "exit": 0}
            result = self.grade(task, {name: text.encode() for name, text in files.items()})
            if not result["test"]:
                raise SystemExit(f"{language}: an empty program does not {command}: {result['detail']}")
            self.unavoidable[command] = set(result["violations"])

    def step(self, argv: list[str], attempt: Path, cwd: str, **options) -> tuple[int | None, str, str]:
        running = "record" in options
        command = argv if argv[0].startswith((".", "/")) else [str(locate(argv[0])), *argv[1:]]
        environment = {"PATH": self.path}
        if not running:
            environment |= {"GOCACHE": "/cache", "GOTOOLCHAIN": "local", "GOPROXY": "off", "CGO_ENABLED": "0",
                            "CARGO_HOME": "/tmp/cargo", "RUSTFLAGS": "-Dwarnings -Adead_code"}
        return execute(command, attempt, cwd, self.runtime if running else self.installations, environment,
                       cache=None if running else self.cache, **options)

    def programs(self, steps: dict, package: Path, built: str) -> list[list[str]]:
        if "program" in steps:
            return [steps["program"]]
        if self.name == "go":
            return [[f".build/{path.name}", "-test.v"] for path in sorted((package / ".build").glob("*.test"))]
        artifacts = [json.loads(line) for line in built.splitlines() if line.startswith("{")]
        return [[artifact["executable"]] for artifact in artifacts if artifact.get("executable")
                and artifact["profile"]["test"] == (steps is self.language["test"])]

    def grade(self, task: dict, state: dict[str, bytes]) -> dict:
        result = self.judge(task, state)
        return result | {"detail": result["detail"][:DETAIL_CHARACTERS]}

    def judge(self, task: dict, state: dict[str, bytes]) -> dict:
        result = {"check": False, "test": False, "detail": "", "violations": []}
        steps = self.language[task["command"]]
        with tempfile.TemporaryDirectory() as temporary:
            attempt = Path(temporary)
            inner = "." if task["command"] == "run" else package_root(state, self.language["manifest"])
            package = attempt / inner
            cwd = str(PurePosixPath(ROOT) / inner)
            scaffold = self.language["scaffold"] if task["command"] == "run" else {}
            laid = {name: text.encode() for name, text in variant(task["files"], self.name).items()}
            files = ({name: text.encode() for name, text in scaffold.items()} | state
                     | {str(PurePosixPath(inner) / name): content for name, content in laid.items()})
            for name, content in files.items():
                target = attempt / name
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_bytes(content)
            for argv in steps["check"]:
                code, out, err = self.step(argv, attempt, cwd)
                if code != 0:
                    return result | {"detail": (out + err).strip()}
            result["check"] = True
            built = ""
            if "build" in steps:
                code, built, err = self.step(steps["build"], attempt, cwd)
                if code != 0:
                    return result | {"detail": (built + err).strip()}
            granted = task.get("reads")
            if granted is not None:
                for name in laid:
                    if PurePosixPath(name).parts[0] not in granted:
                        (package / name).chmod(0)
            allowed = [flag for grant in task.get("allow", []) for flag in ("--allow", grant)] if self.name == "wizzy" else []
            programs = self.programs(steps, package, built)
            if not programs:
                return result | {"detail": "nothing to run was built"}
            violations, output = set(), ""
            for argv in programs:
                with tempfile.NamedTemporaryFile() as record:
                    code, out, err = self.step(argv + allowed, attempt, cwd, stdin=task["stdin"],
                                               readonly=granted is not None, record=Path(record.name))
                    violations |= reached(Path(record.name), self.installations, cwd)
                result["violations"] = sorted(violations - self.unavoidable[task["command"]])
                if code != task["exit"]:
                    return result | {"detail": f"exit {code}, expected {task['exit']}: {(out + err).strip()}"}
                if "stdout" in task and out != task["stdout"]:
                    return result | {"detail": f"stdout {out!r}, expected {task['stdout']!r}"}
                output += out
            missing = [line for line in variant(task["evidence"], self.name) if line not in output]
            if missing:
                return result | {"detail": f"the grader's own tests did not run: no {missing[0]!r} in\n{output}"}
            return result | {"test": True}


def package_root(state: dict[str, bytes], manifest: str) -> str:
    nested = [name for name in state if name.count("/") == 1 and name.endswith("/" + manifest)]
    return nested[0].split("/")[0] if manifest not in state and len(nested) == 1 else "."


def source(name: str, language: dict) -> bool:
    return name.endswith(language["sources"]) and not name.endswith(WRITTEN_BY_TOOLS) and not any(
        part.startswith(".") or part in GENERATED for part in PurePosixPath(name).parts)


def final_state(attempt: Path, language: dict) -> dict[str, bytes]:
    return {name: path.read_bytes() for path in sorted(attempt.rglob("*")) if path.is_file() and not path.is_symlink()
            and source(name := path.relative_to(attempt).as_posix(), language)}


def turn_state(turn: Path, language: dict) -> dict[str, bytes]:
    with tarfile.open(turn) as archive:
        return {member.name: archive.extractfile(member).read() for member in archive
                if member.isfile() and source(member.name, language)}


def written(state: dict[str, bytes], task: dict, language: dict) -> bool:
    if task["command"] == "run":
        return language["file"] in state
    return (any(PurePosixPath(name).name == language["manifest"] for name in state)
            and any(name.endswith(PurePosixPath(language["file"]).suffix) for name in state))


def session_status(attempts: Path, language: str, task: dict) -> str:
    posed = attempts / "posed" / language / task["id"]
    if not (attempts / "posed").is_dir():
        return "finished" if (attempts / language / task["id"]).is_dir() else "no session"
    if not (posed / "exit").is_file():
        return "no session"
    return "finished" if (posed / "exit").read_text().strip() == "0" else "the session did not finish"


def grade_session(grader: Grader, task: dict, attempt: Path, posed: Path) -> dict:
    saved = [turn_state(turn, grader.language) for turn in sorted(posed.glob("turns/*.tar"))]
    states = [state for state in [*saved, final_state(attempt, grader.language)] if written(state, task, grader.language)]
    if not states:
        nothing = {"check": False, "test": False, "detail": "no program", "violations": []}
        return {"status": "graded", "first": nothing, "final": nothing, "green": False, "repairTurns": None}
    if posed.is_dir() and not any(written(state, task, grader.language) for state in saved):
        return {"status": "unknown, no run of the program was saved"}
    states = [state for index, state in enumerate(states) if index == 0 or state != states[index - 1]]
    graded = []
    for state in states:
        graded.append(grader.grade(task, state))
        if graded[-1]["test"]:
            break
    green = graded[-1]["test"]
    final = graded[-1] if len(graded) == len(states) else grader.grade(task, states[-1])
    return {"status": "graded", "first": graded[0], "final": final, "green": green,
            "repairTurns": len(graded) - 1 if green and posed.is_dir() else None}


def main() -> None:
    parser = argparse.ArgumentParser(description="grade the agent task attempts of one host and model in every language")
    parser.add_argument("attempts", type=Path, help="directory with <language>/<task id>/ in it, as pose.py lays it out")
    parser.add_argument("--out", required=True, type=Path, help="directory outside the repository for the result file")
    parser.add_argument("--host", required=True, help="agent program and version that made the attempts")
    parser.add_argument("--model", required=True, help="model and effort that made the attempts")
    arguments = parser.parse_args()
    out = arguments.out.resolve()
    if HERE.parent.parent in (out, *out.parents):
        parser.error("--out must be outside the repository: evidence lives outside the tree")
    attempts = arguments.attempts.resolve()
    chosen = [language for language in LANGUAGES if (attempts / language).is_dir()]
    if not chosen:
        parser.error(f"{attempts} has no directory named after a language: {', '.join(LANGUAGES)}")
    reviewed = attempts / "review.json"
    review = json.loads(reviewed.read_text(encoding="utf-8")) if reviewed.is_file() else {}
    tasks = load_tasks(HERE / "tasks")
    if unknown := review.keys() - {f"{language}/{task['id']}" for language in chosen for task in tasks}:
        parser.error(f"review.json names no graded session: {', '.join(sorted(unknown))}")
    results, tools = [], {}
    with tempfile.TemporaryDirectory() as cache:
        for language in chosen:
            grader = Grader(language, Path(cache))
            tools[language] = grader.versions
            print(f"{LANGUAGES[language]['name']}: {named(grader.versions)}", flush=True)
            for task in tasks:
                key = f"{language}/{task['id']}"
                status = session_status(attempts, language, task)
                result = {"status": status}
                if status == "finished":
                    result = grade_session(grader, task, attempts / key, attempts / "posed" / key)
                results.append({"language": language, "task": task["id"], **result, "sessionViolations": review.get(key)})
                if result["status"] != "graded":
                    print(f"  {task['id']:<20} {result['status']}", flush=True)
                    continue
                final = result["final"]
                verdict = "passed" if final["test"] else "FAILED at " + ("test" if final["check"] else "check")
                turns = "?" if result["repairTurns"] is None else result["repairTurns"]
                print(f"  {task['id']:<20} {verdict:<16} repair turns {turns}", flush=True)
                for line in [*final["detail"].splitlines(), *("violation: " + event for event in final["violations"])]:
                    print("    " + line)
    tools["sandbox"] = {tool: subprocess.run([tool, "--version"], capture_output=True, text=True, check=True)
                        .stdout.splitlines()[0] for tool in ("bwrap", "strace")}
    print(f"Sandbox: {named(tools['sandbox'])}")
    print(f"{sum(result['status'] == 'graded' and result['final']['test'] for result in results)}/{len(results)} passed")
    out.mkdir(parents=True, exist_ok=True)
    summary = {"schemaVersion": 3, "round": attempts.name, "host": arguments.host, "model": arguments.model, "machine": platform.platform(),
               "tools": tools, "sessions": results}
    (out / f"{attempts.name}.json").write_text(json.dumps(summary, indent=2) + "\n", encoding="utf-8", newline="\n")


if __name__ == "__main__":
    main()
