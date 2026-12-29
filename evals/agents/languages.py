import hashlib
import json
import shutil
import subprocess
from pathlib import Path


STANDARD = " Use only the standard library."
CHECKED = {"run": {
    "wizzy": "",
    "python": STANDARD + " It is checked with `mypy --strict main.py` and run with `python3 main.py`.",
    "typescript": " Use only Node's own modules. The directory holds a `package.json`, a `tsconfig.json` and Node's type"
                  " declarations; the program is checked and compiled with `tsc --strict` and the result run with `node`.",
    "go": STANDARD + " The directory holds a `go.mod`; the program is checked with `go vet` and `go build`.",
    "rust": STANDARD + " The directory holds a `Cargo.toml`; the program is checked with `cargo check`, every warning"
            " but `dead_code` denied.",
}, "test": {
    "wizzy": "",
    "python": " Use only the standard library and pytest. It is checked with `mypy --strict .` and tested with `python3 -m pytest`.",
    "typescript": " Use only Node's own modules. It is checked and compiled with `tsc --strict` and tested with `node --test`;"
                  " Node's type declarations are installed.",
    "go": STANDARD + " It is checked with `go vet ./...` and tested with `go test ./...`.",
    "rust": STANDARD + " It is checked with `cargo check --all-targets`, every warning but `dead_code` denied, and"
            " tested with `cargo test`.",
}}

TSC = ["tsc", "-p", ".", "--strict", "--noEmit", "false", "--noEmitOnError", "--rewriteRelativeImportExtensions",
       "--rootDir", ".", "--outDir", ".build"]

HELP = "-h|--help|help|-V|--version|version"

# `sources` are the endings of the files a person writes; whatever else a tool leaves in the directory is no new turn.
# `tools` says when a command is a turn: always, except with a first argument in `quiet`, which runs and checks nothing; or,
# for an interpreter that people also use for other work, only with an argument in `counted`. `refused` is not offered.
# `runtime` names the tools whose installed files a running program needs. What the `empty` programs touch is what
# the language itself touches, so the grader charges it to no attempt.
LANGUAGES = {
    "wizzy": {
        "name": "Wizzy",
        "file": "main.wzi",
        "manifest": "wzi.toml",
        "sources": (".wzi", ".toml"),
        "scaffold": {},
        "empty": {
            "run": {"main.wzi": "fn main() {}\n"},
            "test": {"wzi.toml": '[package]\nname = "empty"\nversion = "0.1.0"\nlevel = "2026"\n',
                     "src/main.wzi": 'fn main() {}\n\ntest "nothing" {\n    assert true\n}\n'},
        },
        "tools": {"wzi": {"quiet": f"{HELP}|skill|explain|levels|fmt", "refused": "serve|lsp|mcp"}},
        "runtime": ["wzi"],
        "versions": [["wzi", "--version"]],
        "run": {"check": [["wzi", "check", "--deny-warnings", "main.wzi"]], "program": ["wzi", "run", "main.wzi"]},
        "test": {"check": [["wzi", "check", "--deny-warnings"]], "program": ["wzi", "test"]},
    },
    "python": {
        "name": "Python",
        "file": "main.py",
        "manifest": "pyproject.toml",
        "sources": (".py", ".toml", ".cfg", ".ini"),
        "scaffold": {},
        "empty": {
            "run": {"main.py": ""},
            "test": {"pyproject.toml": "", "test_empty.py": "def test_nothing() -> None:\n    pass\n"},
        },
        "tools": {"python3": {"counted": "*.py|mypy|pytest|unittest"}, "mypy": {"quiet": HELP}, "pytest": {"quiet": HELP}},
        "runtime": ["python3"],
        "versions": [["python3", "--version"], ["mypy", "--version"], ["python3", "-m", "pytest", "--version"]],
        "run": {"check": [["mypy", "--strict", "main.py"]], "program": ["python3", "main.py"]},
        "test": {"check": [["mypy", "--strict", "."]],
                 "program": ["python3", "-m", "pytest", "-v", "-s", "-o", "addopts=", "-p", "no:cacheprovider"]},
    },
    "typescript": {
        "name": "TypeScript",
        "file": "main.ts",
        "manifest": "package.json",
        "sources": (".ts", ".mts", ".json"),
        "scaffold": {
            "package.json": '{\n  "name": "program",\n  "private": true,\n  "type": "module"\n}\n',
            "tsconfig.json": '{\n  "compilerOptions": {\n    "strict": true,\n    "target": "esnext",\n'
                             '    "module": "nodenext",\n    "types": ["node"],\n'
                             '    "rewriteRelativeImportExtensions": true,\n    "outDir": ".build"\n  }\n}\n',
        },
        "empty": {
            "run": {"main.ts": "export {};\n"},
            "test": {"package.json": '{ "type": "module" }\n',
                     "tsconfig.json": '{ "compilerOptions": { "module": "nodenext", "types": ["node"] } }\n',
                     "empty.test.ts": 'import { test } from "node:test";\n\ntest("nothing", () => {});\n'},
        },
        "tools": {"tsc": {"quiet": f"{HELP}|-v|--init"}, "node": {"counted": "*.js|*.mjs|*.ts|--test"}},
        "runtime": ["node"],
        "versions": [["tsc", "--version"], ["node", "--version"]],
        "run": {"check": [TSC], "program": ["node", ".build/main.js"]},
        "test": {"check": [TSC], "program": ["node", "--test", "--test-isolation=none", "--test-reporter=tap", ".build/**/*.test.js"]},
    },
    "go": {
        "name": "Go",
        "file": "main.go",
        "manifest": "go.mod",
        "sources": (".go", ".mod"),
        "scaffold": {"go.mod": "module program\n\ngo 1.27\n"},
        "empty": {
            "run": {"main.go": "package main\n\nfunc main() {}\n"},
            "test": {"go.mod": "module empty\n\ngo 1.27\n", "empty.go": "package empty\n",
                     "empty_test.go": 'package empty\n\nimport "testing"\n\nfunc TestNothing(t *testing.T) {}\n'},
        },
        "tools": {"go": {"quiet": f"{HELP}|env|doc|list|mod|get|fmt"}},
        "runtime": [],
        "versions": [["go", "version"]],
        "run": {"check": [["go", "vet", "."], ["go", "build", "-o", ".build/program", "."]],
                "program": [".build/program"]},
        "test": {"check": [["go", "vet", "./..."], ["go", "build", "./..."]],
                 "build": ["go", "test", "-c", "-o", ".build/", "./..."]},
    },
    "rust": {
        "name": "Rust",
        "file": "src/main.rs",
        "manifest": "Cargo.toml",
        "sources": (".rs", ".toml"),
        "scaffold": {"Cargo.toml": '[package]\nname = "program"\nversion = "0.1.0"\nedition = "2024"\n'},
        "empty": {
            "run": {"src/main.rs": "fn main() {}\n"},
            "test": {"Cargo.toml": '[package]\nname = "empty"\nversion = "0.1.0"\nedition = "2024"\n',
                     "src/lib.rs": "#[test]\nfn nothing() {}\n"},
        },
        "tools": {"cargo": {"quiet": f"{HELP}|--list|fmt"}, "rustc": {"quiet": f"{HELP}|-vV|--print|--explain"}},
        "runtime": [],
        "versions": [["cargo", "--version"], ["rustc", "--version"]],
        "run": {"check": [["cargo", "check", "--offline", "--target-dir", ".build"]],
                "build": ["cargo", "build", "--offline", "--target-dir", ".build", "--message-format", "json"]},
        "test": {"check": [["cargo", "check", "--offline", "--all-targets", "--target-dir", ".build"]],
                 "build": ["cargo", "test", "--no-run", "--offline", "--target-dir", ".build", "--message-format", "json"]},
    },
}


def variant(choices: dict, language: str):
    return choices[language] if language in choices else choices["else"]


def task_spec(name: str, fields: dict) -> dict:
    defaults = {"command": "run", "parts": {}, "files": {"else": {}}, "evidence": {"else": []}, "stdin": "", "exit": 0}
    return defaults | fields | {"id": name}


def load_tasks(directory: Path) -> list[dict]:
    tasks = [task_spec(path.stem, json.loads(path.read_text(encoding="utf-8")))
             for path in sorted(directory.glob("*.json"))]
    return [task for task in tasks if "waiting" not in task]


def package_root(state: dict, manifest: str) -> str:
    nested = [name for name in state if name.count("/") == 1 and name.endswith("/" + manifest)]
    return nested[0].split("/")[0] if manifest not in state and len(nested) == 1 else "."


def prompt(task: dict, language: str) -> str:
    parts = {name: variant(choices, language) for name, choices in task["parts"].items()}
    return task["prompt"].format(name=LANGUAGES[language]["name"], file=LANGUAGES[language]["file"],
                                 checked=CHECKED[task["command"]][language], **parts)


def locate(tool: str) -> Path:
    found = shutil.which(tool)
    if found is None:
        raise SystemExit(f"{tool} is not on the path")
    if tool in ("cargo", "rustc"):
        # From the root, so that this repository's own toolchain file does not choose the version.
        sysroot = subprocess.run(["rustc", "--print", "sysroot"], cwd="/", capture_output=True, text=True, check=True)
        return Path(sysroot.stdout.strip()) / "bin" / tool
    return Path(found).absolute()


def installation(tool: str) -> Path:
    path = locate(tool)
    return path.resolve() if tool == "wzi" else path.parent.parent


def versions(language: str) -> dict[str, str]:
    found = {}
    for command in LANGUAGES[language]["versions"]:
        tool, *arguments = command
        done = subprocess.run([locate(tool), *arguments], capture_output=True, text=True, check=True)
        found[" ".join(command[:-1])] = (done.stdout + done.stderr).strip()
    if language == "wizzy":
        found["wzi sha256"] = hashlib.sha256(locate("wzi").read_bytes()).hexdigest()
    return found


def named(found: dict[str, str]) -> str:
    return "; ".join(f"{tool}: {version}" for tool, version in found.items())
