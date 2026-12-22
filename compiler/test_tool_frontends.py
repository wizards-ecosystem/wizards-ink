"""Compare frontend sessions with stage 0 and check explicit replies for Wizzy-only requests."""

import argparse
import difflib
import json
import os
import queue
import re
import shutil
import subprocess
import sys
import tempfile
import threading
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path


COMPILER = Path(__file__).resolve().parent
REPOSITORY = COMPILER.parent
sys.path.insert(0, str(REPOSITORY / "scripts"))
from toolchain import stage_library  # noqa: E402
HANDLE = re.compile(r"ws_[0-9a-f]{32}")
KEY = re.compile(r"ed25519(?:-seed)?:[A-Za-z0-9+/]{43}=(?![A-Za-z0-9+/=])")
TIMEOUT = 150
TRANSCRIPTS = {
    "query fits brief": "typed-hole",
    "query session": "query",
    "lsp session": "lsp",
    "mcp modern": "mcp",
}


def fill(value, names):
    if isinstance(value, str):
        for key, replacement in names.items():
            value = value.replace("{" + key + "}", replacement)
        return value
    if isinstance(value, list):
        return [fill(item, names) for item in value]
    if isinstance(value, dict):
        return {fill(key, names): fill(item, names) for key, item in value.items()}
    return value


def encoded(text):
    return text if isinstance(text, bytes) else bytes(text) if isinstance(text, list) else text.encode()


def lay_out(directory, files):
    if directory.exists():
        shutil.rmtree(directory)
    directory.mkdir(parents=True)
    for name, content in files.items():
        path = directory / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(encoded(content))


def tree(directory):
    return {
        str(path.relative_to(directory)): "link" if path.is_symlink() else path.read_bytes().decode(errors="replace")
        for path in sorted(directory.rglob("*")) if path.is_file() or path.is_symlink()
    }


def messages(stream, framed, into):
    while True:
        if framed:
            header = b""
            while not header.endswith(b"\r\n\r\n"):
                byte = stream.read(1)
                if not byte:
                    return into.put(None)
                header += byte
            length = int(header.split(b":", 1)[1].split(b"\r\n", 1)[0])
            body = stream.read(length)
        else:
            body = stream.readline()
            if not body:
                return into.put(None)
        into.put(json.loads(body))


def session(argv, cwd, env, framed, steps, directory, *, reference_run=False):
    process = subprocess.Popen(argv, cwd=cwd, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    arrived = queue.Queue()
    threading.Thread(target=messages, args=(process.stdout, framed, arrived), daemon=True).start()
    transcript = []
    awaited = None

    def settle():
        while awaited is not None and not any(
            reply.get("id") == awaited and "method" not in reply for reply in transcript if reply
        ):
            reply = arrived.get(timeout=TIMEOUT)
            if reply is None:
                return
            transcript.append(reply)

    try:
        for step in steps:
            if reference_run and "expect" in step:
                settle()
                transcript.append({**step["expect"], "id": step["send"]["id"]})
                continue
            if "send" in step or "raw" in step:
                if "{workspace}" in json.dumps(step):
                    settle()
                    handles = HANDLE.findall(json.dumps(transcript))
                    step = fill(step, {"workspace": handles[-1] if handles else ""})
                if "raw" in step:
                    data = encoded(step["raw"])
                else:
                    body = json.dumps(step["send"], ensure_ascii=False).encode()
                    data = f"Content-Length: {len(body)}\r\n\r\n".encode() + body if framed else body + b"\n"
                    awaited = step["send"].get("id", awaited)
                process.stdin.write(data)
                process.stdin.flush()
                continue
            settle()
            path = directory / next(step[key] for key in ("write", "remove", "hardlink", "symlink") if key in step)
            if "write" in step:
                path.write_text(step["text"], encoding="utf-8")
            elif "remove" in step:
                path.unlink()
            elif "hardlink" in step:
                path.hardlink_to(directory / step["to"])
            else:
                path.symlink_to(step["to"])
        process.stdin.close()
    except BrokenPipeError:
        pass
    while (reply := arrived.get(timeout=TIMEOUT)) is not None:
        transcript.append(reply)
    status = process.wait(timeout=TIMEOUT)
    return {"status": status, "messages": transcript}


def command(argv, cwd, env, stdin):
    result = subprocess.run(argv, cwd=cwd, env=env, input=encoded(stdin), capture_output=True, timeout=TIMEOUT)
    output = result.stdout.decode(errors="replace")
    try:
        output = json.loads(output)
    except ValueError:
        pass
    return {"status": result.returncode, "stdout": output, "stderr": result.stderr.decode(errors="replace")}


def canonical(answer):
    text = json.dumps(answer, ensure_ascii=False, sort_keys=True, indent=1)
    for number, handle in enumerate(dict.fromkeys(HANDLE.findall(text))):
        text = text.replace(handle, f"ws_{number}")
    for number, key in enumerate(dict.fromkeys(KEY.findall(text))):
        text = text.replace(key, f"ed25519_{number}")
    return text


def prepare(steps, directory, reference, environment):
    """Build a session's starting tree: each step runs stage 0's wzi, or removes a path."""
    for step in steps:
        if "remove" in step:
            target = directory / step["remove"]
            if directory.resolve() not in target.resolve().parents or target.is_symlink():
                raise ValueError(f"invalid removal in session setup: {target}")
            shutil.rmtree(target)
            continue
        result = subprocess.run([reference, *step["args"]], cwd=step["cwd"], env=environment, capture_output=True, timeout=TIMEOUT)
        if result.returncode != 0:
            raise SystemExit(f"a setup step {step['args']} failed: {result.stderr.decode(errors='replace')}")


# Stands in for wizfiles: the first commit it is asked for waits until the steps given have run.
OVERTAKER = """#!{python}
import json, pathlib, subprocess, sys
request = sys.stdin.buffer.read()
steps = pathlib.Path(__file__).with_name("overtaking.json")
if sys.argv[1:] == ["registry"] and steps.exists() and json.loads(request.split(b"\\n", 1)[0])["action"] == "commit":
    for step in json.loads(steps.read_text(encoding="utf-8")):
        subprocess.run(step["args"], cwd=step["cwd"], check=True, stdout=subprocess.DEVNULL)
    steps.unlink()
sys.exit(subprocess.run([str(pathlib.Path(__file__).with_name("wizfiles-real")), *sys.argv[1:]], input=request).returncode)
"""


def overtaking_toolchain(toolchain, copy, steps, reference):
    shutil.copytree(toolchain, copy)
    host = copy / "bin" / "wizfiles"
    host.rename(host.with_name("wizfiles-real"))
    host.write_text(OVERTAKER.replace("{python}", sys.executable), encoding="utf-8")
    host.chmod(0o755)
    commands = [{"cwd": step["cwd"], "args": [str(Path(reference).resolve()), *step["args"]]} for step in steps]
    host.with_name("overtaking.json").write_text(json.dumps(commands), encoding="utf-8")
    return host.with_name("overtaking.json")


def replay(case, directory, executable, names, environment, framed, reference, *, reference_run=False):
    lay_out(directory, fill(case.get("files", {}), names))
    prepare(fill(case.get("before", []), names), directory, reference, environment)
    if reference_run:
        prepare(fill(case.get("overtaken", []), names), directory, reference, environment)
    env = {**environment, **fill(case.get("env", {}), names)}
    cwd = fill(case.get("cwd", str(COMPILER)), names)
    if "steps" in case:
        answer = session(executable, cwd, env, framed, fill(case["steps"], names), directory,
                         reference_run=reference_run)
    else:
        answer = command(executable, cwd, env, case.get("stdin", b""))
    if case.get("tree"):
        answer["tree"] = tree(directory)
    return canonical(answer)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference", help="stage 0's wzi, which also runs the compiler package when --compiler is absent")
    parser.add_argument("--compiler", type=Path, help="a compiled Wizzy compiler to compare instead of the package")
    parser.add_argument("--transcripts", type=Path,
                        help="run only the typed-hole, query, LSP and MCP sessions and write each one's requests and agreed replies here")
    arguments = parser.parse_args()
    reference = arguments.reference
    if "/" in reference:
        reference = str(Path(reference).resolve())
    compiled = arguments.compiler.resolve() if arguments.compiler is not None else None
    launcher = [str(compiled)] if compiled is not None else [reference, "run", str(COMPILER), "--"]
    cases = json.loads((COMPILER / "frontends.json").read_text(encoding="utf-8"))
    if not isinstance(cases, list) or not all(isinstance(case, dict) for case in cases):
        raise SystemExit("frontends.json must contain a list of sessions")
    cases = [case for case in cases if compiled is not None or not case.get("compiled")]
    if os.name == "nt":  # a script cannot stand in for wizfiles.exe
        cases = [case for case in cases if "overtaken" not in case]
    if arguments.transcripts is not None:
        cases = [case for case in cases if case["name"] in TRANSCRIPTS]
        if len(cases) != len(TRANSCRIPTS):
            raise SystemExit("frontends.json lacks a transcript session")
        arguments.transcripts.mkdir(parents=True, exist_ok=True)
    if not cases:
        raise SystemExit("frontends.json has no sessions for this compiler")
    failures = []
    with tempfile.TemporaryDirectory(prefix="wzi-frontends-") as scratch:
        scratch = Path(scratch)
        toolchain = scratch / "toolchain"
        library = toolchain / "lib" / "wizzy"
        executable = Path(shutil.which(reference) or reference)
        stage_library(library, executable)
        shutil.copytree(REPOSITORY / "crates/wzi/skill", library / "skill")
        (toolchain / "bin").mkdir()
        shutil.copy(executable.with_name("wizfiles" + executable.suffix), toolchain / "bin")
        host = "wizhost" + executable.suffix
        installed = executable.parent.parent / "lib" / "wizzy" / "bin" / host
        (library / "bin").mkdir()
        shutil.copy(installed if installed.is_file() else executable.with_name(host), library / "bin")

        def difference(numbered):
            number, case = numbered
            directory = scratch / str(number) / "case"
            names = {"dir": str(directory), "uri": directory.as_uri(), "toolchain": str(toolchain), "python": sys.executable}
            args = case.get("args")
            mine = ["--toolchain", "{toolchain}", *(case.get("candidate") or args)]
            framed = (args or [""])[0] == "lsp"
            oracle = [reference, *fill(case.get("reference") or args, names)]
            expected = replay(case, directory, oracle, names, dict(os.environ), framed, reference, reference_run=True)
            pending = None
            if "overtaken" in case:
                own = directory.with_name("toolchain")
                pending = overtaking_toolchain(toolchain, own, fill(case["overtaken"], names), executable)
                names = {**names, "toolchain": str(own)}
            actual = replay(case, directory, [*launcher, *fill(mine, names)], names, dict(os.environ), framed, reference)
            if pending is not None and pending.exists():
                return "the publish was never overtaken\n"
            if arguments.transcripts is not None and actual == expected:
                received = json.loads(expected.replace(str(directory), "{dir}"))
                replies = received["messages"] if "messages" in received else [received["stdout"]]
                lines = [
                    {"command": ["wzi", *args], "files": case["files"]}, *case.get("steps", []),
                    *({"reply": reply} for reply in replies), {"status": received["status"]},
                ]
                path = arguments.transcripts / f"{TRANSCRIPTS[case['name']]}.jsonl"
                path.write_text("".join(json.dumps(line, ensure_ascii=False) + "\n" for line in lines), encoding="utf-8", newline="\n")
            return "".join(difflib.unified_diff(
                expected.splitlines(True), actual.splitlines(True), "expected", "compiler", n=2,
            ))

        with ThreadPoolExecutor(os.process_cpu_count()) as pool:
            for case, differs in zip(cases, pool.map(difference, enumerate(cases))):
                if differs:
                    failures.append(case["name"])
                    print(f"--- {case['name']}: the compiler response differs")
                    print(differs, flush=True)
    if failures:
        raise SystemExit(f"{len(failures)} of {len(cases)} sessions differ: {', '.join(failures)}")
    print(f"Wizzy tool frontends passed ({len(cases)} run)")


if __name__ == "__main__":
    main()
