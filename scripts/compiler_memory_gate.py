"""Run deterministic compiler stress cases under a Linux address-space ceiling."""

import argparse
import hashlib
import json
import math
import os
import platform
from pathlib import Path
import signal
import shutil
import stat
import subprocess
import sys
import tempfile
import threading
import time

try:
    import resource
except ImportError:
    resource = None


SCHEMA_VERSION = 1
DEFAULT_ADDRESS_SPACE_MIB = 1024
DEFAULT_TIMEOUT_SECONDS = 60.0
DEFAULT_BUILD_TIMEOUT_SECONDS = 900.0
DEFAULT_REPETITIONS = 2
MAX_LOG_BYTES = 4 * 1024 * 1024
READ_CHUNK_BYTES = 64 * 1024
SOURCE_SCOPES = (
    ".gitignore",
    "Cargo.toml",
    "Cargo.lock",
    "rust-toolchain.toml",
    ".cargo",
    "crates",
    "scripts/compiler_memory_gate.py",
    "scripts/test_compiler_memory_gate.py",
)


def sha256_bytes(data):
    return hashlib.sha256(data).hexdigest()


def _lexical_absolute(path, base):
    path = Path(path)
    if not path.is_absolute():
        path = Path(base) / path
    return Path(os.path.abspath(os.fspath(path)))


def _is_link_like_status(status):
    if stat.S_ISLNK(status.st_mode):
        return True
    reparse = getattr(stat, "FILE_ATTRIBUTE_REPARSE_POINT", 0)
    return bool(reparse and getattr(status, "st_file_attributes", 0) & reparse)


def _lstat(path):
    try:
        return Path(path).lstat()
    except FileNotFoundError:
        return None


def _require_no_link_components(base, path, label):
    base = Path(base)
    path = Path(path)
    relative = path.relative_to(base)
    current = base
    for part in (None, *relative.parts):
        if part is not None:
            current /= part
        status = _lstat(current)
        if status is None:
            continue
        if _is_link_like_status(status):
            raise ValueError(f"{label} contains a symbolic link or junction: {current}")
        if current != path and not stat.S_ISDIR(status.st_mode):
            raise ValueError(f"{label} has a non-directory component: {current}")


def _validate_controlled_path(base, path, label, *, allow_base=False):
    base = _lexical_absolute(base, Path.cwd())
    path = _lexical_absolute(path, base)
    try:
        relative = path.relative_to(base)
    except ValueError as error:
        raise ValueError(f"{label} must be inside {base}") from error
    if not allow_base and not relative.parts:
        raise ValueError(f"{label} must be a proper child of {base}")
    _require_no_link_components(base, path, label)
    canonical_base = base.resolve(strict=False)
    canonical_path = path.resolve(strict=False)
    try:
        canonical_relative = canonical_path.relative_to(canonical_base)
    except ValueError as error:
        raise ValueError(f"{label} resolves outside {base}") from error
    if not allow_base and not canonical_relative.parts:
        raise ValueError(f"{label} must resolve to a proper child of {base}")
    return path


def validate_output(root, output):
    root = _lexical_absolute(root, Path.cwd())
    controlled_root = root / "target"
    output = _lexical_absolute(output, root)
    try:
        return _validate_controlled_path(
            controlled_root, output, "compiler memory gate output"
        )
    except ValueError as error:
        raise ValueError(
            "compiler memory gate output must be a non-link proper child of the "
            "repository target directory"
        ) from error


def reset_directory(path, controlled_root):
    path = _validate_controlled_path(
        controlled_root, path, "directory selected for reset"
    )
    status = _lstat(path)
    if status is not None:
        if not stat.S_ISDIR(status.st_mode):
            raise ValueError(f"expected a directory: {path}")
        shutil.rmtree(path)
    path.mkdir(parents=True)
    _validate_controlled_path(controlled_root, path, "reset directory")


def _regular_file_status(path, base, label):
    path = _validate_controlled_path(base, path, label)
    status = _lstat(path)
    if status is None:
        raise ValueError(f"missing {label}: {path}")
    if _is_link_like_status(status) or not stat.S_ISREG(status.st_mode):
        raise ValueError(f"{label} must be a regular non-link file: {path}")
    return path, status


def _open_regular(path, base, label):
    path, status = _regular_file_status(path, base, label)
    flags = os.O_RDONLY | getattr(os, "O_BINARY", 0)
    if hasattr(os, "O_NOFOLLOW"):
        flags |= os.O_NOFOLLOW
    descriptor = os.open(path, flags)
    opened = os.fstat(descriptor)
    if (
        not stat.S_ISREG(opened.st_mode)
        or (opened.st_dev, opened.st_ino) != (status.st_dev, status.st_ino)
    ):
        os.close(descriptor)
        raise ValueError(f"{label} changed while it was opened")
    return descriptor


def read_regular_bytes(path, base, label, limit=None):
    descriptor = _open_regular(path, base, label)
    try:
        data = bytearray()
        while True:
            chunk = os.read(descriptor, READ_CHUNK_BYTES)
            if not chunk:
                break
            data.extend(chunk)
            if limit is not None and len(data) > limit:
                raise ValueError(f"{label} exceeds the {limit}-byte limit")
        return bytes(data)
    finally:
        os.close(descriptor)


def sha256_file(path, base=None, label="input file"):
    path = Path(path)
    base = Path(base) if base is not None else path.parent
    descriptor = _open_regular(path, base, label)
    digest = hashlib.sha256()
    try:
        while chunk := os.read(descriptor, READ_CHUNK_BYTES):
            digest.update(chunk)
    finally:
        os.close(descriptor)
    return digest.hexdigest()


def write_json(path, document):
    path = Path(path)
    encoded = (
        json.dumps(document, ensure_ascii=True, indent=2, sort_keys=True) + "\n"
    ).encode("ascii")
    descriptor, temporary_name = tempfile.mkstemp(
        dir=path.parent, prefix=f".{path.name}.", suffix=".tmp"
    )
    temporary = Path(temporary_name)
    try:
        with os.fdopen(descriptor, "wb") as destination:
            destination.write(encoded)
            destination.flush()
            os.fsync(destination.fileno())
        temporary.replace(path)
    except BaseException:
        temporary.unlink(missing_ok=True)
        raise


def file_manifest(root):
    root = _lexical_absolute(root, Path.cwd())
    root_status = _lstat(root)
    if (
        root_status is None
        or _is_link_like_status(root_status)
        or not stat.S_ISDIR(root_status.st_mode)
    ):
        raise ValueError(f"manifest root must be a non-link directory: {root}")
    files = {}
    pending = [root]
    while pending:
        directory = pending.pop()
        _validate_controlled_path(
            root,
            directory,
            "manifest directory",
            allow_base=directory == root,
        )
        directory_status = _lstat(directory)
        if (
            directory_status is None
            or _is_link_like_status(directory_status)
            or not stat.S_ISDIR(directory_status.st_mode)
        ):
            raise ValueError(f"manifest directory changed kind: {directory}")
        for entry in sorted(os.scandir(directory), key=lambda item: item.name):
            path = Path(entry.path)
            status = entry.stat(follow_symlinks=False)
            if _is_link_like_status(status):
                raise ValueError(f"manifest input must not be a link: {path}")
            if stat.S_ISDIR(status.st_mode):
                pending.append(path)
            elif stat.S_ISREG(status.st_mode):
                relative = path.relative_to(root).as_posix()
                files[relative] = sha256_file(path, root, "manifest input")
            else:
                raise ValueError(f"manifest input must be a regular file: {path}")
    encoded = json.dumps(files, sort_keys=True, separators=(",", ":")).encode("ascii")
    return {"sha256": sha256_bytes(encoded), "files": files}


def repository_manifest(root):
    root = _lexical_absolute(root, Path.cwd())
    command = [
        "git",
        "ls-files",
        "--cached",
        "--others",
        "--exclude-standard",
        "-z",
        "--",
        *SOURCE_SCOPES,
    ]
    completed = subprocess.run(
        command,
        cwd=root,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        check=False,
    )
    if completed.returncode != 0:
        reason = completed.stderr[:4096].decode("utf-8", errors="replace").strip()
        raise ValueError(f"git ls-files failed: {reason or completed.returncode}")
    try:
        paths = [path for path in completed.stdout.decode("utf-8").split("\0") if path]
    except UnicodeDecodeError as error:
        raise ValueError("source paths must be valid UTF-8") from error
    if len(paths) != len(set(paths)):
        raise ValueError("git ls-files returned a duplicate source path")
    files = {}
    for relative in sorted(paths):
        relative_path = Path(relative)
        if (
            not relative
            or relative_path.is_absolute()
            or ".." in relative_path.parts
            or not any(
                relative == scope or relative.startswith(f"{scope}/")
                for scope in SOURCE_SCOPES
            )
        ):
            raise ValueError(f"git returned an invalid source path: {relative!r}")
        path = _validate_controlled_path(root, root / relative_path, "source manifest path")
        status = _lstat(path)
        if status is None:
            files[relative_path.as_posix()] = "missing"
        else:
            files[relative_path.as_posix()] = sha256_file(
                path, root, "source manifest input"
            )
    encoded = json.dumps(files, sort_keys=True, separators=(",", ":")).encode("ascii")
    return {"sha256": sha256_bytes(encoded), "files": files}


def child_environment(environment):
    result = dict(environment)
    result.pop("RUST_MIN_STACK", None)
    result.update(
        {
            "CARGO_TERM_COLOR": "never",
            "LC_ALL": "C",
            "NO_COLOR": "1",
            "TZ": "UTC",
        }
    )
    return result


def recorded_environment(environment):
    keys = ("CARGO_TERM_COLOR", "LC_ALL", "NO_COLOR", "TZ")
    return {
        "set": {key: environment[key] for key in keys},
        "removed": ["RUST_MIN_STACK"],
    }


def _child_setup(address_space_bytes):
    os.setsid()
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    if address_space_bytes is not None:
        resource.setrlimit(
            resource.RLIMIT_AS,
            (address_space_bytes, address_space_bytes),
        )


def _wait4(process, deadline):
    while True:
        child, status, usage = os.wait4(process.pid, os.WNOHANG)
        if child:
            process.returncode = os.waitstatus_to_exitcode(status)
            return usage
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            return None
        time.sleep(min(0.02, remaining))


def _group_exists(group):
    try:
        os.killpg(group, 0)
        return True
    except ProcessLookupError:
        return False


def _signal_group(group, sent):
    try:
        os.killpg(group, sent)
    except ProcessLookupError:
        pass


def _stop_timed_out(process, grace_seconds):
    group = process.pid
    _signal_group(group, signal.SIGTERM)
    usage = None
    deadline = time.monotonic() + grace_seconds
    while time.monotonic() < deadline:
        if usage is None:
            usage = _wait4(process, min(deadline, time.monotonic() + 0.02))
        if usage is not None and not _group_exists(group):
            return usage, False
        time.sleep(0.01)
    forced = _group_exists(group)
    if forced:
        _signal_group(group, signal.SIGKILL)
    if usage is None:
        _, status, usage = os.wait4(process.pid, 0)
        process.returncode = os.waitstatus_to_exitcode(status)
    return usage, forced


def _stop_remaining_group(group, grace_seconds):
    _signal_group(group, signal.SIGTERM)
    deadline = time.monotonic() + grace_seconds
    while _group_exists(group) and time.monotonic() < deadline:
        time.sleep(0.01)
    forced = _group_exists(group)
    if forced:
        _signal_group(group, signal.SIGKILL)
    return forced


def run_controlled(
    argv,
    cwd,
    environment,
    log_path,
    timeout_seconds,
    address_space_bytes=None,
    termination_grace_seconds=0.5,
    log_limit_bytes=MAX_LOG_BYTES,
    evidence_root=None,
):
    if sys.platform != "linux" or resource is None or not hasattr(os, "wait4"):
        raise RuntimeError("the compiler memory gate requires Linux RLIMIT_AS and wait4")
    if timeout_seconds <= 0 or not math.isfinite(timeout_seconds):
        raise ValueError("timeout_seconds must be finite and positive")
    if termination_grace_seconds <= 0 or not math.isfinite(termination_grace_seconds):
        raise ValueError("termination_grace_seconds must be finite and positive")
    if address_space_bytes is not None and address_space_bytes <= 0:
        raise ValueError("address_space_bytes must be positive")
    if type(log_limit_bytes) is not int or log_limit_bytes <= 0:
        raise ValueError("log_limit_bytes must be a positive integer")

    log_path = Path(log_path)
    if evidence_root is None:
        evidence_root = log_path.parent
    evidence_root = _lexical_absolute(evidence_root, Path.cwd())
    log_path = _validate_controlled_path(evidence_root, log_path, "command log")
    log_path.parent.mkdir(parents=True, exist_ok=True)
    _require_no_link_components(evidence_root, log_path, "command log")
    final_status = _lstat(log_path)
    if final_status is not None and (
        _is_link_like_status(final_status) or not stat.S_ISREG(final_status.st_mode)
    ):
        raise ValueError(f"command log must be a regular non-link file: {log_path}")

    descriptor, temporary_name = tempfile.mkstemp(
        dir=log_path.parent, prefix=f".{log_path.name}.", suffix=".tmp"
    )
    temporary = Path(temporary_name)
    process = None
    timed_out = False
    spawn_error = None
    stream_error = None
    usage = None
    cleanup_required = False
    forced_cleanup = False
    log_bytes_total = 0
    log_bytes_retained = 0
    log_truncated = False
    retained_digest = hashlib.sha256()
    stream_digest = hashlib.sha256()
    reader = None

    def retain(chunk, captured):
        nonlocal log_bytes_total, log_bytes_retained, log_truncated
        log_bytes_total += len(chunk)
        stream_digest.update(chunk)
        remaining = log_limit_bytes - log_bytes_retained
        kept = chunk[: max(0, remaining)]
        if kept:
            captured.write(kept)
            retained_digest.update(kept)
            log_bytes_retained += len(kept)
        if len(chunk) > len(kept):
            log_truncated = True

    def drain(stream, captured):
        nonlocal stream_error
        try:
            while chunk := stream.read(READ_CHUNK_BYTES):
                retain(chunk, captured)
        except BaseException as error:
            stream_error = f"{type(error).__name__}: {error}"

    try:
        with os.fdopen(descriptor, "wb") as captured:
            descriptor = None
            try:
                process = subprocess.Popen(
                    [str(part) for part in argv],
                    cwd=cwd,
                    env=environment,
                    stdin=subprocess.DEVNULL,
                    stdout=subprocess.PIPE,
                    stderr=subprocess.STDOUT,
                    preexec_fn=lambda: _child_setup(address_space_bytes),
                )
            except (OSError, subprocess.SubprocessError) as error:
                spawn_error = f"{type(error).__name__}: {error}"
                retain((spawn_error + "\n").encode("utf-8", errors="replace"), captured)
            if process is not None:
                reader = threading.Thread(
                    target=drain,
                    args=(process.stdout, captured),
                    name="bounded-compiler-memory-log",
                    daemon=True,
                )
                reader.start()
                try:
                    usage = _wait4(process, time.monotonic() + timeout_seconds)
                    if usage is None:
                        timed_out = True
                        cleanup_required = True
                        usage, forced_cleanup = _stop_timed_out(
                            process, termination_grace_seconds
                        )
                    elif _group_exists(process.pid):
                        cleanup_required = True
                        forced_cleanup = _stop_remaining_group(
                            process.pid, termination_grace_seconds
                        )
                except BaseException:
                    _signal_group(process.pid, signal.SIGKILL)
                    if process.returncode is None:
                        try:
                            _, status, _ = os.wait4(process.pid, 0)
                            process.returncode = os.waitstatus_to_exitcode(status)
                        except ChildProcessError:
                            pass
                    raise
                finally:
                    reader.join()
                    process.stdout.close()
            captured.flush()
            os.fsync(captured.fileno())
        temporary.replace(log_path)
    except BaseException:
        if descriptor is not None:
            os.close(descriptor)
        temporary.unlink(missing_ok=True)
        raise

    output = read_regular_bytes(
        log_path, evidence_root, "retained command log", log_limit_bytes
    )
    if len(output) != log_bytes_retained:
        raise RuntimeError("retained command log length changed after capture")
    if sha256_bytes(output) != retained_digest.hexdigest():
        raise RuntimeError("retained command log contents changed after capture")
    exit_code = process.returncode if process is not None else None
    return {
        "exit_code": exit_code,
        "forced_process_group_cleanup": forced_cleanup,
        "process_group_cleanup_required": cleanup_required,
        "log": log_path.relative_to(evidence_root).as_posix(),
        "log_bytes": log_bytes_retained,
        "log_bytes_retained": log_bytes_retained,
        "log_bytes_total": log_bytes_total,
        "log_sha256": retained_digest.hexdigest(),
        "log_stream_sha256": stream_digest.hexdigest(),
        "log_truncated": log_truncated,
        "max_rss_kib": int(usage.ru_maxrss) if usage is not None else None,
        "spawn_error": spawn_error,
        "stream_error": stream_error,
        "termination_signal": -exit_code if exit_code is not None and exit_code < 0 else None,
        "timed_out": timed_out,
    }


def _wide_project(root, module_count, functions_per_module):
    root.mkdir(parents=True)
    imports = []
    body = []
    for module_index in range(module_count):
        module = f"module{module_index:03}"
        alias = f"m{module_index:03}"
        imports.append(f"import {module} as {alias}")
        body.append(f"    let value{module_index:03} = {alias}.value()")
        body.append(f"    let _ = value{module_index:03}")

        functions = ["pub fn value() -> Int {", "    step000(0)", "}", ""]
        for function_index in range(functions_per_module):
            next_index = function_index + 1
            functions.append(f"fn step{function_index:03}(value: Int) -> Int {{")
            if next_index == functions_per_module:
                functions.append("    value + 1")
            else:
                functions.append(f"    step{next_index:03}(value + 1)")
            functions.extend(["}", ""])
        (root / f"{module}.wzi").write_text("\n".join(functions), encoding="utf-8")

    main = imports + ["", "fn main() {"] + body + ["}", ""]
    (root / "main.wzi").write_text("\n".join(main), encoding="utf-8")


def _type_growth(root, layers):
    root.mkdir(parents=True)
    lines = ["fn main() {", "    let value000 = 1"]
    for index in range(1, layers + 1):
        lines.append(f"    let value{index:03} = [value{index - 1:03}]")
    lines.extend([f"    let _ = value{layers:03}", "}", ""])
    (root / "main.wzi").write_text("\n".join(lines), encoding="utf-8")


def generate_workloads(root, module_count=96, functions_per_module=48, growth_layers=600):
    wide = root / "wide"
    growth = root / "type-growth"
    _wide_project(wide, module_count, functions_per_module)
    _type_growth(growth, growth_layers)
    return [
        {
            "name": "wide-import-and-call-graph",
            "cwd": wide,
            "argv": ["check", "main.wzi", "--format", "json"],
            "expected_exit_code": 0,
            "expected_json": {"shape": "exact", "value": []},
        },
        {
            "name": "bounded-inferred-type-growth",
            "cwd": growth,
            "argv": ["check", "main.wzi", "--format", "json"],
            "expected_exit_code": 1,
            "expected_json": {
                "shape": "diagnostics",
                "code": "type-size-limit",
            },
        },
        {
            "name": "declared-work-budget-refusal",
            "cwd": wide,
            "argv": [
                "check",
                "main.wzi",
                "--format",
                "json",
                "--compiler-limits",
                '{"work":65536}',
            ],
            "expected_exit_code": 1,
            "expected_json": {
                "shape": "error",
                "code": "compiler-budget-exceeded",
            },
        },
    ]


def _deterministic_projection(result):
    return {
        key: result[key]
        for key in [
            "exit_code",
            "forced_process_group_cleanup",
            "process_group_cleanup_required",
            "log_bytes",
            "log_bytes_retained",
            "log_bytes_total",
            "log_sha256",
            "log_stream_sha256",
            "log_truncated",
            "spawn_error",
            "stream_error",
            "timed_out",
        ]
    }


def _expected_json_matches(document, expectation):
    if not isinstance(expectation, dict):
        raise ValueError("expected JSON must declare a validation shape")
    if expectation["shape"] == "exact":
        return document == expectation["value"]
    if expectation["shape"] == "diagnostics":
        return isinstance(document, list) and any(
            isinstance(diagnostic, dict)
            and diagnostic.get("code") == expectation["code"]
            for diagnostic in document
        )
    if expectation["shape"] == "error":
        return (
            isinstance(document, dict)
            and isinstance(document.get("error"), dict)
            and document["error"].get("code") == expectation["code"]
        )
    raise ValueError(f"unknown expected JSON shape: {expectation['shape']}")


def _run_json_matches(output, run, expectation):
    if run["log_truncated"] or run["stream_error"] is not None:
        return False
    try:
        encoded = read_regular_bytes(
            output / run["log"], output, "compiler JSON log", MAX_LOG_BYTES
        )
        document = json.loads(encoded.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError, OSError, ValueError):
        return False
    return _expected_json_matches(document, expectation)


def _run_completed_cleanly(run, expected_exit_code, address_space_bytes):
    return (
        run["exit_code"] == expected_exit_code
        and not run["timed_out"]
        and not run["process_group_cleanup_required"]
        and not run["forced_process_group_cleanup"]
        and not run["log_truncated"]
        and run["spawn_error"] is None
        and run["stream_error"] is None
        and run["max_rss_kib"] is not None
        and run["max_rss_kib"] * 1024 <= address_space_bytes
    )


def _failure(stage, error):
    if isinstance(error, BaseException):
        reason = f"{type(error).__name__}: {error}"
    else:
        reason = str(error)
    return {"stage": stage, "reason": reason}


def run_stress_gate(
    wzi,
    output,
    address_space_bytes,
    timeout_seconds,
    repetitions=DEFAULT_REPETITIONS,
    workload_options=None,
    log_limit_bytes=MAX_LOG_BYTES,
    report=None,
):
    output = _lexical_absolute(output, Path.cwd())
    output_status = _lstat(output)
    if (
        output_status is None
        or _is_link_like_status(output_status)
        or not stat.S_ISDIR(output_status.st_mode)
    ):
        raise ValueError(f"evidence root must be a non-link directory: {output}")
    environment = child_environment(os.environ)
    wzi = _lexical_absolute(wzi, Path.cwd())
    _regular_file_status(wzi, wzi.parent, "compiler executable")
    workload_options = workload_options or {}
    if report is None:
        report = {
            "schema_version": SCHEMA_VERSION,
            "gate": "compiler-memory-ceiling",
            "evidence_class": "tested",
        }
    report.update(
        {
            "status": "running",
            "platform": {"system": platform.system(), "machine": platform.machine()},
            "python": platform.python_version(),
            "compiler": {
                "sha256": sha256_file(wzi, wzi.parent, "compiler executable")
            },
            "environment": recorded_environment(environment),
            "limits": {
                "address_space_bytes": address_space_bytes,
                "address_space_mechanism": "Linux RLIMIT_AS",
                "core_dump_bytes": 0,
                "log_bytes": log_limit_bytes,
                "timeout_seconds": timeout_seconds,
                "timeout_cleanup": "SIGTERM then SIGKILL to the child process group",
                "repetitions": repetitions,
            },
            "cases": [],
        }
    )
    report.pop("failure", None)
    write_json(output / "execution.json", report)

    stage = "generate-workloads"
    workload_root = None
    try:
        with tempfile.TemporaryDirectory(prefix="wizzy-compiler-memory-") as directory:
            workload_root = Path(directory)
            cases = generate_workloads(workload_root, **workload_options)
            stage = "manifest-workloads"
            report["workloads"] = {
                case["name"]: file_manifest(case["cwd"]) for case in cases
            }
            for case in cases:
                stage = f"run:{case['name']}"
                source_before = file_manifest(case["cwd"])["sha256"]
                binary_before = sha256_file(
                    wzi, wzi.parent, "compiler executable"
                )
                runs = []
                for repetition in range(1, repetitions + 1):
                    log = output / f"{case['name']}-{repetition}.log"
                    runs.append(
                        run_controlled(
                            [str(wzi), *case["argv"]],
                            case["cwd"],
                            environment,
                            log,
                            timeout_seconds,
                            address_space_bytes,
                            log_limit_bytes=log_limit_bytes,
                            evidence_root=output,
                        )
                    )
                source_after = file_manifest(case["cwd"])["sha256"]
                binary_after = sha256_file(
                    wzi, wzi.parent, "compiler executable"
                )
                projections = [_deterministic_projection(run) for run in runs]
                outputs_deterministic = bool(projections) and all(
                    projection == projections[0] for projection in projections[1:]
                )
                expected_json_present = all(
                    _run_json_matches(output, run, case["expected_json"])
                    for run in runs
                )
                inputs_stable = (
                    source_before == source_after and binary_before == binary_after
                )
                passed = (
                    repetitions >= 2
                    and len(runs) == repetitions
                    and all(
                        _run_completed_cleanly(
                            run, case["expected_exit_code"], address_space_bytes
                        )
                        for run in runs
                    )
                    and outputs_deterministic
                    and expected_json_present
                    and inputs_stable
                )
                report["cases"].append(
                    {
                        "name": case["name"],
                        "argv": ["wzi", *case["argv"]],
                        "expected_exit_code": case["expected_exit_code"],
                        "expected_json": case["expected_json"],
                        "source_sha256": source_before,
                        "inputs_stable": inputs_stable,
                        "expected_json_present": expected_json_present,
                        "outputs_deterministic": outputs_deterministic,
                        "runs": runs,
                        "status": "pass" if passed else "fail",
                    }
                )
                write_json(output / "execution.json", report)
        report["status"] = (
            "pass"
            if len(report["cases"]) == 3
            and all(case["status"] == "pass" for case in report["cases"])
            else "fail"
        )
        if report["status"] == "fail":
            report["failure"] = _failure("stress-cases", "one or more cases failed")
    except BaseException as error:
        report["status"] = "fail"
        report["failure"] = _failure(stage, error)
        if workload_root is not None and workload_root.exists():
            try:
                report["workloads_after_failure"] = file_manifest(workload_root)
            except (OSError, ValueError) as manifest_error:
                report["workloads_after_failure_error"] = _failure(
                    stage, manifest_error
                )["reason"]
    write_json(output / "execution.json", report)
    return report


def _positive_float(text):
    value = float(text)
    if not math.isfinite(value) or value <= 0:
        raise argparse.ArgumentTypeError("must be finite and positive")
    return value


def _positive_int(text):
    value = int(text)
    if value <= 0:
        raise argparse.ArgumentTypeError("must be positive")
    return value


def _build_passed(result):
    return (
        result["exit_code"] == 0
        and not result["timed_out"]
        and not result["process_group_cleanup_required"]
        and not result["forced_process_group_cleanup"]
        and not result["log_truncated"]
        and result["spawn_error"] is None
        and result["stream_error"] is None
    )


def _git_text(root, argv):
    return subprocess.check_output(
        argv,
        cwd=root,
        stdin=subprocess.DEVNULL,
        text=True,
        encoding="utf-8",
        errors="strict",
    ).strip()


def _record_source_snapshot(report, root, output, key, filename):
    provenance = report.setdefault("provenance", {})
    try:
        manifest = repository_manifest(root)
        write_json(output / filename, manifest)
    except BaseException as error:
        provenance[f"{key}_error"] = f"{type(error).__name__}: {error}"
        return None
    provenance[key] = filename
    provenance[f"{key}_sha256"] = manifest["sha256"]
    return manifest


def execute(args, root=None):
    if sys.platform != "linux" or resource is None or not hasattr(os, "wait4"):
        raise ValueError("this gate requires Linux RLIMIT_AS and wait4")
    if args.address_space_mib <= 0:
        raise ValueError("--address-space-mib must be positive")

    root = _lexical_absolute(
        root if root is not None else Path(__file__).resolve().parent.parent,
        Path.cwd(),
    )
    output = validate_output(root, args.output)
    reset_directory(output, root / "target")
    environment = child_environment(os.environ)
    report = {
        "schema_version": SCHEMA_VERSION,
        "gate": "compiler-memory-ceiling",
        "evidence_class": "tested",
        "status": "running",
        "environment": recorded_environment(environment),
        "provenance": {},
    }
    write_json(output / "execution.json", report)

    sources_before = None
    sources_after_build = None
    sources_after_run = None
    stage = "source-manifest-before-build"
    try:
        sources_before = _record_source_snapshot(
            report, root, output, "sources_before_build", "sources-before-build.json"
        )
        if sources_before is None:
            raise ValueError("could not record the source manifest before the build")

        stage = "provenance"
        provenance = report["provenance"]
        provenance.update(
            {
                "commit": _git_text(root, ["git", "rev-parse", "HEAD"]),
                "rustc": _git_text(root, ["rustc", "-vV"]),
                "source_scope": (
                    "Tracked and untracked nonignored workspace crates, workspace Cargo "
                    "files, toolchain configuration, source exclusion rules, and this gate "
                    "with its tests. Cargo.lock records dependency versions and checksums."
                ),
                "rustflags": environment.get("RUSTFLAGS", ""),
                "cargo_encoded_rustflags": environment.get(
                    "CARGO_ENCODED_RUSTFLAGS", ""
                ),
                "rust_min_stack_removed": "RUST_MIN_STACK" in os.environ,
                "working_tree_dirty": bool(
                    subprocess.check_output(
                        ["git", "status", "--porcelain"],
                        cwd=root,
                        stdin=subprocess.DEVNULL,
                    ).strip()
                ),
            }
        )

        if args.wzi is None:
            stage = "build-compiler"
            build_argv = [
                "cargo",
                "build",
                "--quiet",
                "--release",
                "--locked",
                "-p",
                "wzi",
            ]
            build_result = run_controlled(
                build_argv,
                root,
                environment,
                output / "build.log",
                args.build_timeout_seconds,
                log_limit_bytes=args.log_limit_bytes,
                evidence_root=output,
            )
            build = {"mode": "built", "argv": build_argv, **build_result}
            build["status"] = "pass" if _build_passed(build_result) else "fail"
            report["build"] = build
            target = _lexical_absolute(
                environment.get("CARGO_TARGET_DIR", root / "target"), root
            )
            wzi = target / "release" / "wzi"
        else:
            wzi = _lexical_absolute(args.wzi, root)
            _regular_file_status(wzi, wzi.parent, "provided compiler executable")
            report["build"] = {"mode": "provided", "status": "pass"}

        stage = "source-manifest-after-build"
        sources_after_build = _record_source_snapshot(
            report,
            root,
            output,
            "sources_after_build",
            "sources-after-build.json",
        )
        if sources_after_build is None:
            raise ValueError("could not record the source manifest after the build")

        if report["build"]["status"] != "pass":
            report["status"] = "fail"
            report["failure"] = _failure(
                "build-compiler", "the compiler build did not complete cleanly"
            )
        else:
            stage = "validate-compiler"
            _regular_file_status(wzi, wzi.parent, "compiler executable")
            stage = "stress-cases"
            report = run_stress_gate(
                wzi,
                output,
                args.address_space_mib * 1024 * 1024,
                args.timeout_seconds,
                log_limit_bytes=args.log_limit_bytes,
                report=report,
            )
    except BaseException as error:
        report["status"] = "fail"
        report["failure"] = _failure(stage, error)
    finally:
        sources_after_run = _record_source_snapshot(
            report, root, output, "sources_after_run", "sources-after-run.json"
        )
        snapshots = (sources_before, sources_after_build, sources_after_run)
        if all(snapshot is not None for snapshot in snapshots):
            stable = all(
                snapshot["sha256"] == snapshots[0]["sha256"]
                for snapshot in snapshots[1:]
            )
            report["provenance"]["status"] = "stable" if stable else "stale"
            if not stable:
                report["status"] = "fail"
                report.setdefault(
                    "failure",
                    _failure(
                        "source-stability",
                        "the source manifest changed during the gate",
                    ),
                )
        else:
            report["provenance"]["status"] = "unknown"
            report["status"] = "fail"
            report.setdefault(
                "failure",
                _failure(
                    "source-stability", "too few source manifests proved stability"
                ),
            )
        try:
            report["provenance"]["harness_sha256"] = sha256_file(
                Path(__file__), root, "memory gate harness"
            )
        except BaseException as error:
            report["provenance"]["harness_sha256_error"] = (
                f"{type(error).__name__}: {error}"
            )
            report["status"] = "fail"
            report.setdefault("failure", _failure("harness-digest", error))
        if report["status"] == "running":
            report["status"] = "fail"
            report["failure"] = _failure(
                stage, "the gate ended without a terminal result"
            )
        write_json(output / "execution.json", report)

    return 0 if report["status"] == "pass" else 1


def parse_args(argv=None):
    parser = argparse.ArgumentParser(
        description=__doc__,
        formatter_class=argparse.ArgumentDefaultsHelpFormatter,
    )
    parser.add_argument(
        "--output",
        type=Path,
        default=Path("target/compiler-memory-gate"),
        help="write the report, logs, and source manifests here",
    )
    parser.add_argument("--wzi", type=Path, help="use an already-built compiler")
    parser.add_argument(
        "--address-space-mib",
        type=int,
        default=DEFAULT_ADDRESS_SPACE_MIB,
        help="Linux address-space ceiling for each compiler process",
    )
    parser.add_argument(
        "--timeout-seconds",
        type=_positive_float,
        default=DEFAULT_TIMEOUT_SECONDS,
        help="wall-clock timeout for each compiler process",
    )
    parser.add_argument(
        "--build-timeout-seconds",
        type=_positive_float,
        default=DEFAULT_BUILD_TIMEOUT_SECONDS,
        help="wall-clock timeout for the uncapped compiler build",
    )
    parser.add_argument(
        "--log-limit-bytes",
        type=_positive_int,
        default=MAX_LOG_BYTES,
        help="retain at most this many bytes from each command",
    )
    return parser.parse_args(argv)


def main(argv=None):
    parser_args = parse_args(argv)
    if sys.platform != "linux" or resource is None or not hasattr(os, "wait4"):
        raise ValueError("this gate requires Linux RLIMIT_AS and wait4")
    return execute(parser_args)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        print(error, file=sys.stderr)
        sys.exit(1)
