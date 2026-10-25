"""WZAUDIT: process evidence and input identities shared by the audit runners."""
import datetime as dt
import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import time
import uuid

SUITE = Path(__file__).resolve().parent.parent
REPO = SUITE.parent.parent


def cargo_binary(target, name):
    return target / "release" / (name + ".exe" if sys.platform == "win32" else name)


DEFAULT_WZI = cargo_binary(REPO / "target", "wzi")


def sha256(path):
    with Path(path).open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def decode(value):
    return value.decode("utf-8", "replace") if isinstance(value, bytes) else value or ""


def run(command, timeout, cwd=REPO):
    command = [str(part) for part in command]
    started = time.perf_counter()
    result = {"command": command, "cwd": str(cwd), "exit": None, "stdout": "", "stderr": "", "timeout": False, "error": None}
    try:
        process = subprocess.run(command, cwd=cwd, capture_output=True, timeout=timeout)
        result.update(exit=process.returncode, stdout=decode(process.stdout), stderr=decode(process.stderr))
    except subprocess.TimeoutExpired as error:
        result.update(timeout=True, stdout=decode(error.stdout), stderr=decode(error.stderr))
    except OSError as error:
        result["error"] = str(error)
    result["seconds"] = round(time.perf_counter() - started, 6)
    result["panic"] = "panicked at" in result["stderr"] or "internal error:" in result["stderr"]
    return result


def successful(result):
    return result["exit"] == 0 and not result["timeout"] and not result["error"] and not result["panic"]


def executable(value):
    candidate = Path(value).expanduser()
    resolved = candidate.resolve() if candidate.is_file() else Path(shutil.which(str(value)) or "")
    if not resolved.is_file():
        raise ValueError(f"executable does not exist: {value}")
    return str(resolved.resolve())


def tree_identity(paths):
    digest = hashlib.sha256()
    files = []
    for path in sorted(set(Path(path).resolve() for path in paths)):
        item = {"file": path.relative_to(REPO).as_posix(), "sha256": sha256(path)}
        digest.update(json.dumps(item, sort_keys=True).encode())
        files.append(item)
    return {"sha256": digest.hexdigest(), "files": files}


def compiler_identity():
    paths = [REPO / "Cargo.toml", REPO / "Cargo.lock"]
    paths.extend(path for name in ("rust-toolchain", "rust-toolchain.toml", "build.rs") if (path := REPO / name).is_file())
    paths.extend(path for path in (REPO / "crates").rglob("*") if path.is_file() and "target" not in path.parts)
    paths.extend(path for path in (REPO / ".cargo").rglob("*") if path.is_file())
    return tree_identity(paths)


def provenance(wzi, build=False):
    before = compiler_identity()
    build_result = None
    if build:
        if Path(wzi).resolve() != DEFAULT_WZI.resolve():
            raise ValueError("--build uses the workspace release binary; omit --wzi")
        build_result = run(["cargo", "build", "--release", "-p", "wzi", "--locked", "--target-dir", REPO / "target", "--message-format=json"], 1800)
        if not successful(build_result):
            raise ValueError(f"release build failed: {build_result['stderr']}")
        messages = [json.loads(line) for line in build_result["stdout"].splitlines()]
        artifacts = [message["executable"] for message in messages if message.get("reason") == "compiler-artifact" and message.get("target", {}).get("name") == "wzi" and message.get("executable")]
        if len(artifacts) != 1:
            raise ValueError("release build did not identify exactly one wzi executable")
        wzi = artifacts[0]
    wzi = executable(wzi)
    version = run([wzi, "--version"], 30)
    if not successful(version):
        raise ValueError(f"cannot query wzi version: {version}")
    after = compiler_identity()
    if before["sha256"] != after["sha256"]:
        raise ValueError("compiler inputs changed while identifying the binary; retry after edits finish")
    return {
        "binary": {"path": wzi, "sha256": sha256(wzi), "version": version},
        "compiler_inputs": after, "source_binding": "built-from-recorded-inputs" if build else "unattested",
        "build": build_result, "git_head": run(["git", "rev-parse", "HEAD"], 30),
        "git_status": run(["git", "status", "--porcelain=v1"], 30),
        "rustc": run(["rustc", "-Vv"], 30), "cargo": run(["cargo", "-V"], 30),
        "build_environment": {name: os.environ.get(name) for name in ("RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "RUSTC", "RUSTC_WRAPPER", "RUSTC_WORKSPACE_WRAPPER", "CARGO_BUILD_TARGET")},
        "platform": platform.platform(), "python": platform.python_version(),
    }


def stamp():
    return dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%d-%H%M%S") + "-" + uuid.uuid4().hex[:8]


def write_json(path, payload):
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    temporary = path.with_name(path.name + "." + uuid.uuid4().hex + ".tmp")
    temporary.write_text(json.dumps(payload, indent=2, ensure_ascii=False) + "\n", encoding="utf-8", newline="\n")
    os.replace(temporary, path)


def markdown(value):
    return str(value).replace("|", "\\|").replace("\n", " ").replace("\r", " ")
