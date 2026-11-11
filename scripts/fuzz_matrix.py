"""Run the bounded Linux AFL fuzz matrix and retain reproducible evidence."""

import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import selectors
import shutil
import signal
import stat
import subprocess
import sys
import tempfile
import time
import tomllib


SCHEMA_VERSION = 4
TARGETS = (
    "lexer",
    "parser",
    "formatter_idempotence",
    "checker_rollback",
    "bytecode_validator",
    "backend_differential",
    "compiler_budgets",
    "binding_contract",
    "component_imports",
    "package_file_parser",
    "package_resolver",
)
DEFAULT_FUZZ_SECONDS = 300
DEFAULT_BUILD_TIMEOUT_SECONDS = 900.0
DEFAULT_REPLAY_TIMEOUT_SECONDS = 10.0
DEFAULT_CMIN_TIMEOUT_SECONDS = 600.0
DEFAULT_FUZZ_TIMEOUT_SLACK_SECONDS = 30.0
DEFAULT_STREAM_DRAIN_TIMEOUT_SECONDS = 0.5
PROCESS_GROUP_DRAIN_GRACE_SECONDS = 0.25
REPLAY_REPETITIONS = 2
EXPECTED_CARGO_AFL_VERSION = "0.18.2"
AFL_EXECUTION_TIMEOUT_MILLISECONDS = 30_000
MAX_LOG_BYTES = 1024 * 1024
MAX_AFL_STATS_BYTES = 64 * 1024
MAX_CORE_PATTERN_BYTES = 4096
MAX_SEED_INVENTORY_BYTES = 1024 * 1024
READ_CHUNK_BYTES = 64 * 1024
SEED_INVENTORY_VERSION = 1
MIN_SEED_SHAPES = 3
TARGET_SEED_ENCODINGS = {
    "lexer": "lossy-utf8-source",
    "parser": "lossy-utf8-source",
    "formatter_idempotence": "lossy-utf8-source",
    "checker_rollback": "u16le-work-and-source",
    "bytecode_validator": "portable-image-v1",
    "backend_differential": "cyclic-byte-choices",
    "compiler_budgets": "nine-profile-choices-and-source",
    "binding_contract": "lossy-utf8-source",
    "component_imports": "byte-choices",
    "package_file_parser": "lossy-utf8-package-file",
    "package_resolver": "package-universe-choices",
}
SEED_ORIGIN_SCOPES = (
    "examples",
    "crates/wizc/tests/fixtures",
    "crates/wizc/tests/support/generated.rs",
    "fuzz/fixtures",
    "fuzz/fuzz_targets",
)
SOURCE_SCOPES = (
    ".gitignore",
    "Cargo.toml",
    "Cargo.lock",
    "rust-toolchain.toml",
    ".cargo",
    "crates/wizc",
    "crates/wizrt",
    "fuzz",
    "scripts/fuzz_matrix.py",
    "scripts/test_fuzz_matrix.py",
)
AFL_STATS_FIELDS = (
    "start_time",
    "last_update",
    "run_time",
    "execs_done",
    "execs_per_sec",
    "cycles_done",
    "corpus_count",
    "corpus_favored",
    "corpus_found",
    "corpus_imported",
    "max_depth",
    "cur_item",
    "pending_favs",
    "pending_total",
    "stability",
    "bitmap_cvg",
    "saved_crashes",
    "saved_hangs",
    "exec_timeout",
)


def sha256_bytes(data):
    return hashlib.sha256(data).hexdigest()


def sha256_file(path):
    digest = hashlib.sha256()
    with Path(path).open("rb") as source:
        while chunk := source.read(READ_CHUNK_BYTES):
            digest.update(chunk)
    return digest.hexdigest()


def write_json(path, document):
    path = Path(path)
    encoded = (
        json.dumps(document, ensure_ascii=True, indent=2, sort_keys=True) + "\n"
    ).encode("utf-8")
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


def _regular_file_status(path, base, label, *, executable=False):
    path = _validate_controlled_path(base, path, label)
    status = _lstat(path)
    if status is None:
        raise ValueError(f"missing {label}: {path}")
    if _is_link_like_status(status) or not stat.S_ISREG(status.st_mode):
        raise ValueError(f"{label} must be a regular non-link file: {path}")
    if executable and not os.access(path, os.X_OK):
        raise ValueError(f"{label} must be executable: {path}")
    return path, status


def _read_bounded_regular_file(path, base, label, limit):
    path, status = _regular_file_status(path, base, label)
    if status.st_size > limit:
        raise ValueError(f"{label} exceeds the {limit}-byte limit")
    flags = os.O_RDONLY | getattr(os, "O_BINARY", 0)
    if hasattr(os, "O_NOFOLLOW"):
        flags |= os.O_NOFOLLOW
    descriptor = os.open(path, flags)
    try:
        opened = os.fstat(descriptor)
        if not stat.S_ISREG(opened.st_mode):
            raise ValueError(f"{label} changed while it was opened")
        if (opened.st_dev, opened.st_ino) != (status.st_dev, status.st_ino):
            raise ValueError(f"{label} changed while it was opened")
        data = bytearray()
        while len(data) <= limit:
            chunk = os.read(descriptor, min(READ_CHUNK_BYTES, limit + 1 - len(data)))
            if not chunk:
                break
            data.extend(chunk)
        if len(data) > limit or os.read(descriptor, 1):
            raise ValueError(f"{label} exceeds the {limit}-byte limit")
        return bytes(data), opened
    finally:
        os.close(descriptor)


def _hash_regular_file(path, base, label, *, executable=False):
    path, status = _regular_file_status(
        path, base, label, executable=executable
    )
    flags = os.O_RDONLY | getattr(os, "O_BINARY", 0)
    if hasattr(os, "O_NOFOLLOW"):
        flags |= os.O_NOFOLLOW
    descriptor = os.open(path, flags)
    try:
        opened = os.fstat(descriptor)
        if (
            not stat.S_ISREG(opened.st_mode)
            or (opened.st_dev, opened.st_ino) != (status.st_dev, status.st_ino)
        ):
            raise ValueError(f"{label} changed while it was opened")
        digest = hashlib.sha256()
        while chunk := os.read(descriptor, READ_CHUNK_BYTES):
            digest.update(chunk)
        return path, opened, digest.hexdigest()
    finally:
        os.close(descriptor)


def validate_targets(targets):
    selected = tuple(targets)
    unknown = [target for target in selected if target not in TARGETS]
    if unknown:
        raise ValueError(f"unknown fuzz target: {unknown[0]}")
    if len(set(selected)) != len(selected):
        raise ValueError("fuzz targets must not be repeated")
    if not selected:
        raise ValueError("at least one fuzz target is required")
    return selected


def _inventory_object(pairs):
    found = {}
    for key, value in pairs:
        if key in found:
            raise ValueError(f"seed inventory repeats key: {key}")
        found[key] = value
    return found


def validate_seed_inventory(root):
    root = Path(root).resolve()
    fuzz_root = root / "fuzz"
    inventory_path = fuzz_root / "corpus" / "inventory.json"
    data, _ = _read_bounded_regular_file(
        inventory_path,
        fuzz_root,
        "fuzz seed inventory",
        MAX_SEED_INVENTORY_BYTES,
    )
    try:
        document = json.loads(
            data.decode("utf-8"), object_pairs_hook=_inventory_object
        )
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        raise ValueError("fuzz seed inventory must be valid UTF-8 JSON") from error
    if not isinstance(document, dict) or set(document) != {"version", "targets"}:
        raise ValueError("fuzz seed inventory must contain only version and targets")
    if document["version"] != SEED_INVENTORY_VERSION:
        raise ValueError(
            f"fuzz seed inventory version must be {SEED_INVENTORY_VERSION}"
        )
    targets = document["targets"]
    if not isinstance(targets, dict) or set(targets) != set(TARGETS):
        raise ValueError(
            "fuzz seed inventory must describe exactly the fixed target set"
        )

    validated = {}
    entry_keys = {"encoding", "origins", "path", "sha256", "shape"}
    for target in TARGETS:
        entries = targets[target]
        if not isinstance(entries, list) or len(entries) < MIN_SEED_SHAPES:
            raise ValueError(
                f"fuzz seed inventory target {target} needs at least "
                f"{MIN_SEED_SHAPES} coverage shapes"
            )
        expected_encoding = TARGET_SEED_ENCODINGS[target]
        paths = set()
        shapes = set()
        digests = set()
        target_entries = {}
        for entry in entries:
            if not isinstance(entry, dict) or set(entry) != entry_keys:
                raise ValueError(
                    f"fuzz seed inventory entry for {target} has an invalid schema"
                )
            relative = entry["path"]
            if (
                not isinstance(relative, str)
                or not relative
                or Path(relative).name != relative
            ):
                raise ValueError(
                    f"fuzz seed inventory path for {target} must be one file name"
                )
            if relative in paths:
                raise ValueError(f"fuzz seed inventory repeats {target}/{relative}")
            paths.add(relative)
            shape = entry["shape"]
            if not isinstance(shape, str) or not shape.strip() or shape in shapes:
                raise ValueError(
                    f"fuzz seed inventory target {target} needs unique nonempty shapes"
                )
            shapes.add(shape)
            if entry["encoding"] != expected_encoding:
                raise ValueError(
                    f"fuzz seed inventory target {target} must use "
                    f"{expected_encoding} encoding"
                )
            digest = entry["sha256"]
            if (
                not isinstance(digest, str)
                or len(digest) != 64
                or any(character not in "0123456789abcdef" for character in digest)
                or digest in digests
            ):
                raise ValueError(
                    f"fuzz seed inventory target {target} needs unique lowercase "
                    "SHA-256 digests"
                )
            seed = fuzz_root / "corpus" / target / relative
            _, _, actual_digest = _hash_regular_file(
                seed, fuzz_root / "corpus" / target, "fuzz corpus seed"
            )
            if actual_digest != digest:
                raise ValueError(
                    f"fuzz seed inventory digest differs for {target}/{relative}"
                )
            digests.add(digest)
            origins = entry["origins"]
            if (
                not isinstance(origins, list)
                or not origins
                or any(not isinstance(origin, str) for origin in origins)
                or len(origins) != len(set(origins))
            ):
                raise ValueError(
                    f"fuzz seed inventory target {target} needs distinct origins"
                )
            for origin in origins:
                if not origin:
                    raise ValueError(
                        "fuzz seed inventory has an invalid origin for "
                        f"{target}/{relative}"
                    )
                origin_path = Path(origin)
                if (
                    origin_path.is_absolute()
                    or ".." in origin_path.parts
                    or not any(
                        origin == scope or origin.startswith(f"{scope}/")
                        for scope in SEED_ORIGIN_SCOPES
                    )
                ):
                    raise ValueError(
                        "fuzz seed inventory has an invalid origin for "
                        f"{target}/{relative}"
                    )
                _regular_file_status(root / origin_path, root, "fuzz seed origin")
            target_entries[relative] = entry

        corpus = fuzz_root / "corpus" / target
        actual_paths = {
            path.relative_to(corpus).as_posix() for path in _seed_files(corpus)
        }
        if actual_paths != paths:
            raise ValueError(
                f"fuzz seed inventory paths differ from corpus files for {target}"
            )
        validated[target] = target_entries
    return validated


def validate_manifest(root):
    root = Path(root).resolve()
    fuzz_root = root / "fuzz"
    manifest = fuzz_root / "Cargo.toml"
    manifest_data, _ = _read_bounded_regular_file(
        manifest, root, "fuzz manifest", MAX_LOG_BYTES
    )
    document = tomllib.loads(manifest_data.decode("utf-8"))
    bins = document.get("bin", [])
    if not isinstance(bins, list):
        raise ValueError("fuzz/Cargo.toml bin entries must be a list")
    names = tuple(entry.get("name") for entry in bins if isinstance(entry, dict))
    if names != TARGETS:
        raise ValueError(
            "fuzz/Cargo.toml targets must exactly match: " + ", ".join(TARGETS)
        )
    for target, entry in zip(TARGETS, bins):
        expected = {
            "name": target,
            "path": f"fuzz_targets/{target}.rs",
            "test": False,
            "doc": False,
            "bench": False,
        }
        if entry != expected:
            raise ValueError(
                f"fuzz target {target} must bind only to {expected['path']}"
            )
        _regular_file_status(
            fuzz_root / "fuzz_targets" / f"{target}.rs",
            fuzz_root,
            "fuzz target source",
        )
        for kind in ("corpus", "regressions"):
            directory = _validate_controlled_path(
                fuzz_root,
                fuzz_root / kind / target,
                f"fuzz {kind} directory",
            )
            status = _lstat(directory)
            if status is None or not stat.S_ISDIR(status.st_mode):
                raise ValueError(f"missing fuzz {kind} directory: {directory}")
    validate_seed_inventory(root)
    return manifest


def validate_output(root, output):
    root = _lexical_absolute(root, Path.cwd())
    controlled_root = root / "target"
    output = _lexical_absolute(output, root)
    try:
        return _validate_controlled_path(
            controlled_root, output, "fuzz output directory"
        )
    except ValueError as error:
        raise ValueError(
            "fuzz output must be a non-link proper child of the repository "
            "target directory"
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


def source_manifest(root):
    root = Path(root).resolve()
    completed = subprocess.run(
        [
            "git",
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
            "--",
            *SOURCE_SCOPES,
        ],
        cwd=root,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        check=False,
    )
    if completed.returncode != 0:
        reason = completed.stderr[:4096].decode("utf-8", errors="replace").strip()
        raise ValueError(f"git ls-files failed: {reason or completed.returncode}")
    try:
        entries = completed.stdout.decode("utf-8").split("\0")
    except UnicodeDecodeError as error:
        raise ValueError("source paths must be valid UTF-8") from error
    if entries and entries[-1] == "":
        entries.pop()
    if len(entries) != len(set(entries)):
        raise ValueError("git ls-files returned a duplicate source path")

    files = {}
    for relative in sorted(entries):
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
        path = _validate_controlled_path(
            root, root / relative_path, "source manifest path"
        )
        status = _lstat(path)
        if status is None:
            files[relative_path.as_posix()] = "missing"
        elif not stat.S_ISREG(status.st_mode):
            raise ValueError(f"source must be a regular non-link file: {relative}")
        else:
            _, _, digest = _hash_regular_file(path, root, "source manifest file")
            files[relative_path.as_posix()] = digest
    encoded = json.dumps(files, sort_keys=True, separators=(",", ":")).encode("ascii")
    return {"sha256": sha256_bytes(encoded), "files": files}


def _git_text(root, argv):
    try:
        return subprocess.check_output(
            argv,
            cwd=root,
            text=True,
            encoding="utf-8",
            errors="replace",
            stderr=subprocess.DEVNULL,
        ).strip()
    except (OSError, subprocess.CalledProcessError):
        return None


def cargo_configuration_policy(root, environment, ancestors=None):
    root = Path(root).resolve()
    cargo_home_source = "CARGO_HOME"
    cargo_home_value = environment.get("CARGO_HOME")
    if not cargo_home_value:
        home = environment.get("HOME")
        if not home:
            raise ValueError("Cargo configuration policy requires CARGO_HOME or HOME")
        cargo_home_source = "HOME/.cargo"
        cargo_home_value = Path(home) / ".cargo"
    cargo_home_value = Path(cargo_home_value)
    if not cargo_home_value.is_absolute():
        raise ValueError("the effective Cargo home must be an absolute path")
    cargo_home = _lexical_absolute(cargo_home_value, root)

    repository_config = []
    repository_config_paths = set()
    for name in ("config.toml", "config"):
        path = root / ".cargo" / name
        repository_config_paths.add(path)
        status = _lstat(path)
        if status is None:
            repository_config.append(
                {"path": path.relative_to(root).as_posix(), "status": "absent"}
            )
            continue
        _, _, digest = _hash_regular_file(
            path, root, "repository Cargo configuration"
        )
        repository_config.append(
            {
                "path": path.relative_to(root).as_posix(),
                "sha256": digest,
                "status": "source-bound",
            }
        )

    external_directories = [cargo_home]
    ancestors = root.parents if ancestors is None else ancestors
    external_directories.extend(Path(parent) / ".cargo" for parent in ancestors)
    external_config = []
    seen = set()
    for directory in external_directories:
        for name in ("config.toml", "config"):
            path = _lexical_absolute(directory / name, root)
            if path in repository_config_paths or path in seen:
                continue
            seen.add(path)
            if _lstat(path) is not None:
                raise ValueError(
                    "Cargo configuration outside the source-bound repository is "
                    f"not allowed: {path}"
                )
            external_config.append({"path": str(path), "status": "absent"})

    try:
        cargo_home.relative_to(root / "target")
        evidence_local = True
    except ValueError:
        evidence_local = False
    return {
        "cargo_home": str(cargo_home),
        "cargo_home_evidence_local": evidence_local,
        "cargo_home_source": cargo_home_source,
        "external_config": sorted(external_config, key=lambda item: item["path"]),
        "external_config_policy": "must-be-absent",
        "repository_config": repository_config,
    }


def controlled_environment(environment, cargo_target_dir):
    passthrough = (
        "CARGO_HOME",
        "HOME",
        "PATH",
        "RUSTUP_HOME",
        "SYSTEMROOT",
        "TEMP",
        "TMP",
        "TMPDIR",
        "USERPROFILE",
        "WINDIR",
    )
    result = {key: environment[key] for key in passthrough if environment.get(key)}
    result.update(
        {
            "AFL_NO_UI": "1",
            "AFL_SKIP_CPUFREQ": "1",
            "CARGO_INCREMENTAL": "0",
            "CARGO_NET_OFFLINE": "true",
            "CARGO_TARGET_DIR": str(Path(cargo_target_dir).resolve()),
            "CARGO_TERM_COLOR": "never",
            "LANG": "C",
            "LC_ALL": "C",
            "NO_COLOR": "1",
            "RUST_BACKTRACE": "0",
            "TZ": "UTC",
        }
    )
    return result


def core_pattern_policy(path=Path("/proc/sys/kernel/core_pattern")):
    path = Path(path)
    data, _ = _read_bounded_regular_file(
        path, path.parent, "Linux core_pattern", MAX_CORE_PATTERN_BYTES
    )
    try:
        text = data.decode("ascii")
    except UnicodeDecodeError as error:
        raise ValueError("Linux core_pattern must be ASCII") from error
    lines = text.splitlines()
    if len(lines) != 1 or not lines[0]:
        raise ValueError("Linux core_pattern must contain one nonempty pattern")
    pattern = lines[0]
    if pattern.startswith("|"):
        raise ValueError(
            "Linux core_pattern pipes crashes to a userspace handler; AFL cannot "
            "safely qualify crash detection on this host"
        )
    return {
        "path": str(path.resolve()),
        "pattern": pattern,
        "sha256": sha256_bytes(data),
    }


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


def _stop_group(process, grace_seconds):
    _signal_group(process.pid, signal.SIGTERM)
    deadline = time.monotonic() + grace_seconds
    while time.monotonic() < deadline:
        if process.poll() is not None and not _group_exists(process.pid):
            return False
        time.sleep(0.01)
    forced = _group_exists(process.pid)
    if forced:
        _signal_group(process.pid, signal.SIGKILL)
    if process.returncode is None:
        process.wait()
    return forced


def run_controlled(
    argv,
    cwd,
    environment,
    log_path,
    timeout_seconds,
    stdin_path=None,
    termination_grace_seconds=0.5,
    log_limit_bytes=MAX_LOG_BYTES,
    evidence_root=None,
    stream_drain_timeout_seconds=DEFAULT_STREAM_DRAIN_TIMEOUT_SECONDS,
    group_drain_grace_seconds=PROCESS_GROUP_DRAIN_GRACE_SECONDS,
):
    if sys.platform != "linux":
        raise RuntimeError("the AFL fuzz matrix requires Linux process groups")
    if timeout_seconds <= 0 or not math.isfinite(timeout_seconds):
        raise ValueError("timeout_seconds must be finite and positive")
    if termination_grace_seconds <= 0 or not math.isfinite(termination_grace_seconds):
        raise ValueError("termination_grace_seconds must be finite and positive")
    if group_drain_grace_seconds <= 0 or not math.isfinite(group_drain_grace_seconds):
        raise ValueError("group_drain_grace_seconds must be finite and positive")
    if not isinstance(log_limit_bytes, int) or log_limit_bytes <= 0:
        raise ValueError("log_limit_bytes must be a positive integer")
    if stream_drain_timeout_seconds <= 0 or not math.isfinite(
        stream_drain_timeout_seconds
    ):
        raise ValueError(
            "stream_drain_timeout_seconds must be finite and positive"
        )

    log_path = Path(log_path)
    log_path.parent.mkdir(parents=True, exist_ok=True)
    started = time.monotonic()
    process = None
    spawn_error = None
    timed_out = False
    cleanup_required = False
    forced_cleanup = False
    input_file = None
    stream_error = None
    log_total = 0
    log_truncated = False
    stream_drain_timed_out = False
    retained_output = bytearray()
    group_drain = {
        "grace_seconds": group_drain_grace_seconds,
        "members_at_leader_exit": None,
        "drained_within_grace": None,
        "drain_seconds": None,
    }

    def retain(chunk):
        nonlocal log_total, log_truncated
        log_total += len(chunk)
        remaining = log_limit_bytes - len(retained_output)
        if remaining > 0:
            retained_output.extend(chunk[:remaining])
        if len(chunk) > remaining:
            log_truncated = True

    with log_path.open("xb") as captured:
        try:
            if stdin_path is not None:
                input_file = Path(stdin_path).open("rb")
            process = subprocess.Popen(
                [str(part) for part in argv],
                cwd=cwd,
                env=environment,
                stdin=input_file if input_file is not None else subprocess.DEVNULL,
                stdout=subprocess.PIPE,
                stderr=subprocess.STDOUT,
                start_new_session=True,
            )
        except (OSError, subprocess.SubprocessError) as error:
            spawn_error = f"{type(error).__name__}: {error}"
            encoded = (spawn_error + "\n").encode("utf-8", errors="replace")
            retain(encoded)
        finally:
            if process is None and input_file is not None:
                input_file.close()

        if process is not None:
            output_stream = process.stdout
            output_descriptor = output_stream.fileno()
            os.set_blocking(output_descriptor, False)
            selector = selectors.DefaultSelector()
            selector.register(output_descriptor, selectors.EVENT_READ)
            process_deadline = started + timeout_seconds
            leader_observed_at = None
            group_deadline = None
            drain_deadline = None
            output_closed = False
            try:
                while True:
                    now = time.monotonic()
                    process.poll()
                    if process.returncode is None and now >= process_deadline:
                        timed_out = True
                        cleanup_required = True
                        forced_cleanup = _stop_group(
                            process, termination_grace_seconds
                        )
                    if process.returncode is not None and leader_observed_at is None:
                        leader_observed_at = time.monotonic()
                        if timed_out:
                            if _group_exists(process.pid):
                                forced_cleanup = (
                                    _stop_group(process, termination_grace_seconds)
                                    or forced_cleanup
                                )
                            drain_deadline = (
                                time.monotonic() + stream_drain_timeout_seconds
                            )
                        else:
                            group_drain["members_at_leader_exit"] = _group_exists(
                                process.pid
                            )
                            group_deadline = (
                                leader_observed_at + group_drain_grace_seconds
                            )
                    if drain_deadline is None and group_deadline is not None:
                        checked = time.monotonic()
                        if not _group_exists(process.pid) and checked < group_deadline:
                            group_drain["drained_within_grace"] = True
                            group_drain["drain_seconds"] = round(
                                checked - leader_observed_at, 3
                            )
                            drain_deadline = checked + stream_drain_timeout_seconds
                        elif checked >= group_deadline:
                            group_drain["drained_within_grace"] = False
                            cleanup_required = True
                            forced_cleanup = (
                                _stop_group(process, termination_grace_seconds)
                                or forced_cleanup
                            )
                            drain_deadline = (
                                time.monotonic() + stream_drain_timeout_seconds
                            )

                    if process.returncode is None:
                        deadline, interval = process_deadline, 0.05
                    elif drain_deadline is None:
                        deadline, interval = group_deadline, 0.005
                    else:
                        deadline, interval = drain_deadline, 0.05
                    wait_seconds = max(
                        0.0, min(interval, deadline - time.monotonic())
                    )
                    if output_closed:
                        if wait_seconds:
                            time.sleep(wait_seconds)
                        events = ()
                    else:
                        events = selector.select(wait_seconds)
                    for _, _ in events:
                        try:
                            chunk = os.read(output_descriptor, READ_CHUNK_BYTES)
                        except BlockingIOError:
                            continue
                        except OSError as error:
                            stream_error = f"{type(error).__name__}: {error}"
                            output_closed = True
                            selector.unregister(output_descriptor)
                            break
                        if chunk:
                            retain(chunk)
                        else:
                            output_closed = True
                            selector.unregister(output_descriptor)

                    if drain_deadline is None:
                        continue
                    if output_closed:
                        break
                    if time.monotonic() >= drain_deadline:
                        stream_drain_timed_out = True
                        stream_error = (
                            "output pipe remained open after process cleanup for "
                            f"{stream_drain_timeout_seconds:g} seconds"
                        )
                        break
            except BaseException:
                _signal_group(process.pid, signal.SIGKILL)
                if process.returncode is None:
                    process.wait()
                raise
            finally:
                selector.close()
                output_stream.close()
                if input_file is not None:
                    input_file.close()
        captured.write(retained_output)
        captured.flush()

    output = log_path.read_bytes()
    log_retained = len(retained_output)
    if len(output) != log_retained:
        raise RuntimeError("retained command log length changed after capture")
    exit_code = process.returncode if process is not None else None
    if evidence_root is None:
        retained_log_path = log_path.name
    else:
        retained_log_path = _validate_controlled_path(
            evidence_root, log_path, "command log"
        ).relative_to(_lexical_absolute(evidence_root, Path.cwd())).as_posix()
    return {
        "argv": [str(part) for part in argv],
        "exit_code": exit_code,
        "forced_process_group_cleanup": forced_cleanup,
        "process_group_cleanup_required": cleanup_required,
        "process_group_drain": group_drain,
        "log": retained_log_path,
        "log_bytes": log_retained,
        "log_bytes_retained": log_retained,
        "log_bytes_total": log_total,
        "log_sha256": sha256_bytes(output),
        "log_truncated": log_truncated,
        "seconds": round(time.monotonic() - started, 3),
        "spawn_error": spawn_error,
        "stream_error": stream_error,
        "stream_drain_timed_out": stream_drain_timed_out,
        "termination_signal": (
            -exit_code if exit_code is not None and exit_code < 0 else None
        ),
        "timed_out": timed_out,
    }


def build_command(manifest, target):
    validate_targets([target])
    return [
        "cargo",
        "afl",
        "build",
        "--manifest-path",
        str(Path(manifest).resolve()),
        "--locked",
        "--bin",
        target,
    ]


def fuzz_command(input_dir, output_dir, binary, seconds):
    if isinstance(seconds, bool) or not isinstance(seconds, int) or seconds <= 0:
        raise ValueError("fuzz seconds must be a positive integer")
    return [
        "cargo",
        "afl",
        "fuzz",
        "-i",
        str(Path(input_dir).resolve()),
        "-o",
        str(Path(output_dir).resolve()),
        "-s",
        "1",
        "-Z",
        "-m",
        "none",
        "-t",
        str(AFL_EXECUTION_TIMEOUT_MILLISECONDS),
        "-V",
        str(seconds),
        "--",
        str(Path(binary).resolve()),
    ]


def cmin_command(input_dir, output_dir, binary):
    return [
        "cargo",
        "afl",
        "cmin",
        "-i",
        str(Path(input_dir).resolve()),
        "-o",
        str(Path(output_dir).resolve()),
        "-m",
        "none",
        "-t",
        str(AFL_EXECUTION_TIMEOUT_MILLISECONDS),
        "--",
        str(Path(binary).resolve()),
    ]


def tmin_command(input_path, output_path, binary, finding_kind):
    if finding_kind not in {"crashes", "hangs"}:
        raise ValueError(f"unknown AFL finding kind: {finding_kind}")
    command = [
        "cargo",
        "afl",
        "tmin",
        "-i",
        str(Path(input_path).resolve()),
        "-o",
        str(Path(output_path).resolve()),
        "-m",
        "none",
        "-t",
        str(AFL_EXECUTION_TIMEOUT_MILLISECONDS),
    ]
    if finding_kind == "hangs":
        command.append("-H")
    return [*command, "--", str(Path(binary).resolve())]


def _seed_files(directory):
    directory = Path(directory)
    files = []
    for path in sorted(directory.rglob("*")):
        status = _lstat(path)
        if status is not None and _is_link_like_status(status):
            raise ValueError(f"seed tree contains a symbolic link or junction: {path}")
        if (
            status is not None
            and stat.S_ISREG(status.st_mode)
            and path.name != ".gitkeep"
        ):
            files.append(path)
    return files


def stage_seeds(root, target, destination, corpus_destination, evidence_root):
    validate_targets([target])
    root = Path(root).resolve()
    evidence_root = _lexical_absolute(evidence_root, Path.cwd())
    destination = _validate_controlled_path(
        evidence_root, destination, "staged seed directory"
    )
    corpus_destination = _validate_controlled_path(
        evidence_root, corpus_destination, "staged corpus directory"
    )
    if corpus_destination == destination:
        raise ValueError("staged corpus and fuzz input directories must differ")
    reset_directory(destination, evidence_root)
    reset_directory(corpus_destination, evidence_root)

    def copy_seed(source, staged, digest):
        if _lstat(staged) is None:
            shutil.copyfile(source, staged)
        _, _, staged_digest = _hash_regular_file(
            staged, staged.parent, "staged fuzz seed"
        )
        if staged_digest != digest:
            raise ValueError(f"staged fuzz seed digest differs: {staged}")

    sources = []
    for kind in ("corpus", "regressions"):
        directory = _validate_controlled_path(
            root / "fuzz", root / "fuzz" / kind / target, f"{kind} seed directory"
        )
        for path in _seed_files(directory):
            resolved, _ = _regular_file_status(path, directory, "fuzz seed")
            _, _, digest = _hash_regular_file(resolved, directory, "fuzz seed")
            staged = destination / digest
            copy_seed(resolved, staged, digest)
            cmin_staged = None
            if kind == "corpus":
                cmin_staged = corpus_destination / digest
                copy_seed(staged, cmin_staged, digest)
            sources.append(
                {
                    "cmin_staged": (
                        cmin_staged.relative_to(evidence_root).as_posix()
                        if cmin_staged is not None
                        else None
                    ),
                    "kind": kind,
                    "path": resolved.relative_to(root).as_posix(),
                    "sha256": digest,
                    "staged": staged.relative_to(evidence_root).as_posix(),
                }
            )
    if not sources:
        raise ValueError(f"fuzz target has no corpus or regression seeds: {target}")
    return sources


def _replay_seeds(
    root, binary, target_root, evidence_root, environment, timeout_seconds, seeds
):
    replay_cwd = str(Path(root).resolve())
    replay_environment = {key: environment[key] for key in sorted(environment)}
    cases = []
    for index, seed in enumerate(seeds, start=1):
        runs = []
        for repetition in range(1, REPLAY_REPETITIONS + 1):
            log = target_root / f"replay-{index:03}-{repetition}.log"
            stdin_path = (Path(evidence_root) / seed["staged"]).resolve()
            run = run_controlled(
                [str(binary)],
                root,
                environment,
                log,
                timeout_seconds,
                stdin_path=stdin_path,
                evidence_root=evidence_root,
            )
            run.update(
                {
                    "cwd": replay_cwd,
                    "environment": replay_environment,
                    "stdin": str(stdin_path),
                }
            )
            runs.append(run)
        projections = [
            {
                key: run[key]
                for key in (
                    "exit_code",
                    "log_bytes",
                    "log_sha256",
                    "log_truncated",
                    "process_group_cleanup_required",
                    "spawn_error",
                    "stream_error",
                    "stream_drain_timed_out",
                    "timed_out",
                )
            }
            for run in runs
        ]
        passed = (
            all(_command_passed(run) for run in runs)
            and all(projection == projections[0] for projection in projections[1:])
        )
        cases.append(
            {
                "kind": seed["kind"],
                "path": seed["path"],
                "sha256": seed["sha256"],
                "runs": runs,
                "outputs_deterministic": all(
                    projection == projections[0] for projection in projections[1:]
                ),
                "status": "pass" if passed else "fail",
            }
        )
    return cases


def _afl_findings(output, evidence_root):
    findings = []
    output = _lexical_absolute(output, Path.cwd())
    evidence_root = _lexical_absolute(evidence_root, Path.cwd())
    status = _lstat(output)
    if status is None:
        raise ValueError(f"AFL output directory is missing: {output}")
    _validate_controlled_path(evidence_root, output, "AFL output directory")
    if _is_link_like_status(status) or not stat.S_ISDIR(status.st_mode):
        raise ValueError(f"AFL output must be a regular non-link directory: {output}")
    finding_directories = {}
    for kind in ("crashes", "hangs"):
        directory = output / "default" / kind
        directory_status = _lstat(directory)
        if (
            directory_status is None
            or _is_link_like_status(directory_status)
            or not stat.S_ISDIR(directory_status.st_mode)
        ):
            raise ValueError(f"AFL output is missing its {kind} directory")
        finding_directories[directory] = kind
    for current, directories, names in os.walk(output, followlinks=False):
        current = Path(current)
        directories.sort()
        names.sort()
        for name in [*directories, *names]:
            candidate = current / name
            candidate_status = _lstat(candidate)
            if candidate_status is None:
                raise ValueError(f"AFL output changed during inspection: {candidate}")
            if _is_link_like_status(candidate_status):
                raise ValueError(
                    f"AFL output contains a symbolic link or junction: {candidate}"
                )
        finding_kind = finding_directories.get(current)
        if finding_kind is None:
            continue
        for name in sorted(directories):
            _regular_file_status(
                current / name, output, "AFL crash or hang finding"
            )
        for name in sorted(names):
            if name == "README.txt":
                _regular_file_status(current / name, output, "AFL finding metadata")
                continue
            path, _, digest = _hash_regular_file(
                current / name, output, "AFL crash or hang finding"
            )
            findings.append(
                {
                    "kind": finding_kind,
                    "path": path.relative_to(evidence_root).as_posix(),
                    "sha256": digest,
                }
            )
    return sorted(
        findings,
        key=lambda finding: (finding["kind"], finding["path"], finding["sha256"]),
    )


def _afl_stats(output, evidence_root, requested_run_seconds):
    if (
        isinstance(requested_run_seconds, bool)
        or not isinstance(requested_run_seconds, int)
        or requested_run_seconds <= 0
    ):
        raise ValueError("requested AFL run time must be a positive integer")
    output = _lexical_absolute(output, Path.cwd())
    path = output / "default" / "fuzzer_stats"
    data, _ = _read_bounded_regular_file(
        path, output, "AFL fuzzer_stats", MAX_AFL_STATS_BYTES
    )
    try:
        text = data.decode("utf-8")
    except UnicodeDecodeError as error:
        raise ValueError("AFL fuzzer_stats must be valid UTF-8") from error
    fields = {}
    for line_number, line in enumerate(text.splitlines(), start=1):
        if not line.strip():
            continue
        if ":" not in line:
            raise ValueError(f"invalid AFL fuzzer_stats line {line_number}")
        key, value = (part.strip() for part in line.split(":", 1))
        if (
            not key
            or not key[0].isalpha()
            or not all(
                character.isascii()
                and (character.isalnum() or character == "_")
                for character in key
            )
            or not value
        ):
            raise ValueError(f"invalid AFL fuzzer_stats line {line_number}")
        if key in fields:
            raise ValueError(f"duplicate AFL fuzzer_stats key: {key}")
        fields[key] = value

    def numeric_field(key):
        value = fields.get(key)
        if value is None or not value.isascii() or not value.isdigit():
            raise ValueError(f"AFL fuzzer_stats requires an integer {key}")
        return int(value, 10)

    run_time = numeric_field("run_time")
    if run_time < requested_run_seconds:
        raise ValueError(
            f"AFL fuzzer_stats run_time {run_time} seconds is shorter than "
            f"the requested {requested_run_seconds} seconds"
        )
    execs_done = numeric_field("execs_done")
    if execs_done <= 0:
        raise ValueError("AFL fuzzer_stats execs_done must be positive")
    for key in ("saved_crashes", "saved_hangs"):
        numeric_field(key)
    evidence_root = _lexical_absolute(evidence_root, Path.cwd())
    return {
        "path": path.relative_to(evidence_root).as_posix(),
        "bytes": len(data),
        "sha256": sha256_bytes(data),
        "duration": {
            "requested_seconds": requested_run_seconds,
            "run_time_seconds": run_time,
        },
        "fields": {key: fields[key] for key in AFL_STATS_FIELDS if key in fields},
    }


def _validate_afl_finding_counts(stats, findings):
    for field, kind in (("saved_crashes", "crashes"), ("saved_hangs", "hangs")):
        reported = int(stats["fields"][field], 10)
        retained = sum(finding["kind"] == kind for finding in findings)
        if reported != retained:
            raise ValueError(
                f"AFL fuzzer_stats {field} reports {reported}, but "
                f"{retained} {kind} finding file(s) were retained"
            )


def _harness_evidence(binary, build_root, evidence_root):
    binary, status, digest = _hash_regular_file(
        binary, build_root, "built fuzz harness", executable=True
    )
    evidence_root = _lexical_absolute(evidence_root, Path.cwd())
    return {
        "path": binary.relative_to(evidence_root).as_posix(),
        "bytes": status.st_size,
        "executable": True,
        "sha256": digest,
    }


def suggested_minimization_commands(
    root,
    binary,
    findings,
    target_root,
    evidence_root,
    environment,
):
    evidence_root = _lexical_absolute(evidence_root, Path.cwd())
    target_root = _validate_controlled_path(
        evidence_root, target_root, "fuzz target evidence directory"
    )
    minimized_findings = _validate_controlled_path(
        target_root, target_root / "minimized-findings", "minimized finding directory"
    )
    if findings:
        minimized_findings.mkdir(parents=True, exist_ok=True)
    tmin = []
    for index, finding in enumerate(findings):
        output_path = minimized_findings / f"{index:04d}-{finding['sha256']}"
        tmin.append(
            {
                "argv": tmin_command(
                    Path(evidence_root) / finding["path"],
                    output_path,
                    binary,
                    finding["kind"],
                ),
                "finding": finding["path"],
                "output_parent": output_path.parent.relative_to(
                    evidence_root
                ).as_posix(),
            }
        )
    return {
        "execution_status": "not-run",
        "cwd": str(Path(root).resolve()),
        "environment": {key: environment[key] for key in sorted(environment)},
        "tmin": tmin,
        "tracked_corpus_mutation": (
            "none; review minimized artifacts before copying them"
        ),
    }


def _file_inventory(directory, evidence_root, label):
    evidence_root = _lexical_absolute(evidence_root, Path.cwd())
    directory = _validate_controlled_path(evidence_root, directory, label)
    status = _lstat(directory)
    if status is None:
        return None
    if _is_link_like_status(status) or not stat.S_ISDIR(status.st_mode):
        raise ValueError(f"{label} must be a regular non-link directory: {directory}")
    files = []
    for path in sorted(directory.iterdir()):
        _, opened, digest = _hash_regular_file(path, directory, f"{label} entry")
        files.append({"bytes": opened.st_size, "name": path.name, "sha256": digest})
    encoded = json.dumps(files, sort_keys=True, separators=(",", ":")).encode("utf-8")
    return {
        "file_count": len(files),
        "files": files,
        "path": directory.relative_to(evidence_root).as_posix(),
        "sha256": sha256_bytes(encoded),
    }


def run_corpus_minimization(
    root,
    binary,
    corpus_input_dir,
    target_root,
    evidence_root,
    environment,
    timeout_seconds,
):
    evidence_root = _lexical_absolute(evidence_root, Path.cwd())
    target_root = _validate_controlled_path(
        evidence_root, target_root, "fuzz target evidence directory"
    )
    corpus_input_dir = _validate_controlled_path(
        target_root, corpus_input_dir, "corpus minimization input"
    )
    minimized_corpus = _validate_controlled_path(
        target_root, target_root / "minimized-corpus", "minimized corpus output"
    )
    if _lstat(minimized_corpus) is not None:
        raise ValueError(f"minimized corpus output already exists: {minimized_corpus}")
    input_before = _file_inventory(
        corpus_input_dir, evidence_root, "corpus minimization input"
    )
    if input_before is None or not input_before["file_count"]:
        raise ValueError("corpus minimization input has no staged corpus seeds")

    run = run_controlled(
        cmin_command(corpus_input_dir, minimized_corpus, binary),
        root,
        environment,
        target_root / "cmin.log",
        timeout_seconds,
        evidence_root=evidence_root,
    )
    record = {
        **run,
        "cwd": str(Path(root).resolve()),
        "environment": {key: environment[key] for key in sorted(environment)},
        "input": input_before,
        "input_unchanged": None,
        "output": None,
        "output_subset_of_input": None,
        "status": "fail",
        "tracked_corpus_mutation": (
            "none; minimized output stays under target/ for review"
        ),
    }
    command_passed = _command_passed(run)
    failures = []
    if not command_passed:
        failures.append(_command_failure_reason("cargo afl cmin", run))
    if run["spawn_error"] is None:
        try:
            input_after = _file_inventory(
                corpus_input_dir, evidence_root, "corpus minimization input"
            )
            record["input_unchanged"] = input_after == input_before
            if not record["input_unchanged"]:
                failures.append("cargo afl cmin changed its staged input")
            output = _file_inventory(
                minimized_corpus, evidence_root, "minimized corpus output"
            )
            record["output"] = output
            if output is None:
                if command_passed:
                    failures.append("cargo afl cmin created no output directory")
            else:
                input_digests = {entry["sha256"] for entry in input_before["files"]}
                output_digests = [entry["sha256"] for entry in output["files"]]
                record["output_subset_of_input"] = len(output_digests) == len(
                    set(output_digests)
                ) and set(output_digests) <= input_digests
                if not output_digests:
                    failures.append("cargo afl cmin selected no inputs")
                if not record["output_subset_of_input"]:
                    failures.append(
                        "cargo afl cmin output is not a distinct subset of its input"
                    )
        except Exception as error:
            failures.append(f"{type(error).__name__}: {error}")
    record["status"] = "fail" if failures else "pass"
    return record, failures


def _target_paths(output, target):
    target_root = Path(output) / "targets" / target
    return {
        "root": target_root,
        "input": target_root / "input",
        "corpus_input": target_root / "corpus-input",
        "afl_output": target_root / "afl-output",
        "binary": Path(output) / "build" / "debug" / target,
    }


def _command_passed(result):
    return (
        result["exit_code"] == 0
        and result["spawn_error"] is None
        and result["stream_error"] is None
        and not result["stream_drain_timed_out"]
        and not result["log_truncated"]
        and not result["timed_out"]
        and not result["process_group_cleanup_required"]
        and not result["forced_process_group_cleanup"]
    )


def _command_failure_reason(name, result):
    reasons = []
    if result["spawn_error"] is not None:
        reasons.append(result["spawn_error"])
    if result["stream_error"] is not None:
        reasons.append(f"output capture failed: {result['stream_error']}")
    if result["timed_out"]:
        reasons.append("timed out")
    drain = result["process_group_drain"]
    if drain["drained_within_grace"] is False:
        reasons.append(
            f"process group outlived the {drain['grace_seconds']:g}-second drain grace"
        )
    if result["process_group_cleanup_required"]:
        reasons.append("required process-group cleanup")
    if result["forced_process_group_cleanup"]:
        reasons.append("required forced process-group cleanup")
    if result["log_truncated"]:
        reasons.append(
            f"log exceeded {result['log_bytes_retained']} retained bytes "
            f"({result['log_bytes_total']} total bytes)"
        )
    if result["exit_code"] != 0:
        reasons.append(f"exited with code {result['exit_code']}")
    return f"{name} failed: " + "; ".join(reasons or ["unknown command failure"])


def _failure(stage, reason):
    return {"stage": stage, "reason": str(reason)[:4096]}


def run_matrix(
    root,
    output,
    targets=TARGETS,
    fuzz_seconds=DEFAULT_FUZZ_SECONDS,
    build_timeout_seconds=DEFAULT_BUILD_TIMEOUT_SECONDS,
    replay_timeout_seconds=DEFAULT_REPLAY_TIMEOUT_SECONDS,
    fuzz_timeout_slack_seconds=DEFAULT_FUZZ_TIMEOUT_SLACK_SECONDS,
    cmin_timeout_seconds=DEFAULT_CMIN_TIMEOUT_SECONDS,
    environment=None,
):
    if sys.platform != "linux":
        raise RuntimeError("the AFL fuzz matrix requires Linux")
    selected = validate_targets(targets)
    if (
        isinstance(fuzz_seconds, bool)
        or not isinstance(fuzz_seconds, int)
        or fuzz_seconds <= 0
    ):
        raise ValueError("fuzz_seconds must be a positive integer")
    for name, value in (
        ("build_timeout_seconds", build_timeout_seconds),
        ("replay_timeout_seconds", replay_timeout_seconds),
        ("fuzz_timeout_slack_seconds", fuzz_timeout_slack_seconds),
        ("cmin_timeout_seconds", cmin_timeout_seconds),
    ):
        if value <= 0 or not math.isfinite(value):
            raise ValueError(f"{name} must be finite and positive")

    root = Path(root).resolve()
    output = validate_output(root, output)
    reset_directory(output, root / "target")
    cargo_target_dir = output / "build"
    report = {
        "schema_version": SCHEMA_VERSION,
        "gate": "afl-fuzz-matrix",
        "evidence_class": "tested",
        "status": "running",
        "platform": None,
        "python": None,
        "configuration": {
            "targets": list(selected),
            "complete_matrix": selected == TARGETS,
            "fuzz_seconds_per_target": fuzz_seconds,
            "build_timeout_seconds": build_timeout_seconds,
            "replay_timeout_seconds": replay_timeout_seconds,
            "fuzz_process_timeout_seconds": fuzz_seconds + fuzz_timeout_slack_seconds,
            "cmin_timeout_seconds": cmin_timeout_seconds,
            "afl_random_seed": 1,
            "afl_queue_order": "sequential",
            "afl_memory_limit": "none",
            "afl_execution_timeout_milliseconds": AFL_EXECUTION_TIMEOUT_MILLISECONDS,
            "replay_repetitions": REPLAY_REPETITIONS,
            "maximum_retained_log_bytes": MAX_LOG_BYTES,
            "maximum_fuzzer_stats_bytes": MAX_AFL_STATS_BYTES,
            "stream_drain_timeout_seconds": (
                DEFAULT_STREAM_DRAIN_TIMEOUT_SECONDS
            ),
            "process_group_drain_grace_seconds": PROCESS_GROUP_DRAIN_GRACE_SECONDS,
            "cargo_configuration": None,
            "controlled_environment": None,
        },
        "provenance": {},
        "targets": [],
    }
    failures = []
    sources_before = None
    cargo_configuration_before = None
    host_environment = dict(os.environ if environment is None else environment)
    stage = "initialization"
    interrupted = None

    def fail(failure_stage, reason):
        failure = _failure(failure_stage, reason)
        failures.append(failure)
        return failure

    try:
        (output / "targets").mkdir()
        stage = "host-crash-policy"
        core_pattern = core_pattern_policy()
        stage = "initialization"
        controlled_env = controlled_environment(
            host_environment, cargo_target_dir
        )
        report["platform"] = {
            "system": platform.system(),
            "machine": platform.machine(),
            "core_pattern": core_pattern,
        }
        report["python"] = {
            "executable": sys.executable,
            "python3_on_controlled_path": shutil.which(
                "python3", path=controlled_env.get("PATH")
            ),
            "version": platform.python_version(),
        }
        report["configuration"]["controlled_environment"] = {
            key: controlled_env[key] for key in sorted(controlled_env)
        }
        report["provenance"].update(
            {
                "source_commit": _git_text(root, ["git", "rev-parse", "HEAD"]),
                "working_tree_status": _git_text(
                    root, ["git", "status", "--porcelain"]
                ),
                "runner_sha256": sha256_file(Path(__file__)),
            }
        )

        stage = "source-manifest-before"
        sources_before = source_manifest(root)
        write_json(output / "sources-before.json", sources_before)
        report["provenance"].update(
            {
                "source_sha256": sources_before["sha256"],
                "sources_before": "sources-before.json",
            }
        )

        stage = "cargo-configuration-before"
        cargo_configuration_before = cargo_configuration_policy(
            root, host_environment
        )
        report["configuration"]["cargo_configuration"] = {
            "before": cargo_configuration_before,
            "after": None,
            "stable": None,
        }

        stage = "manifest-validation"
        manifest = validate_manifest(root)

        stage = "tool-versions"
        cargo_afl = run_controlled(
            ["cargo", "afl", "--version"],
            root,
            controlled_env,
            output / "cargo-afl-version.log",
            30,
            evidence_root=output,
        )
        cargo_afl_data, _ = _read_bounded_regular_file(
            output / cargo_afl["log"], output, "cargo-afl version log", MAX_LOG_BYTES
        )
        cargo_afl_text = cargo_afl_data.decode("utf-8", errors="replace").strip()
        rustc = run_controlled(
            ["rustc", "-vV"],
            root,
            controlled_env,
            output / "rustc-version.log",
            30,
            evidence_root=output,
        )
        rustc_data, _ = _read_bounded_regular_file(
            output / rustc["log"], output, "rustc version log", MAX_LOG_BYTES
        )
        rustc_text = rustc_data.decode("utf-8", errors="replace").strip()
        report["tools"] = {
            "cargo_afl": {
                **cargo_afl,
                "version": cargo_afl_text,
                "expected_version": EXPECTED_CARGO_AFL_VERSION,
            },
            "rustc": {**rustc, "version": rustc_text},
        }
        tools_ok = True
        if not _command_passed(cargo_afl):
            fail(
                "tool-versions",
                _command_failure_reason("cargo afl --version", cargo_afl),
            )
            tools_ok = False
        expected_afl = f"cargo-afl {EXPECTED_CARGO_AFL_VERSION}"
        if not (
            cargo_afl_text == expected_afl
            or cargo_afl_text.startswith(expected_afl + " ")
        ):
            fail(
                "tool-versions",
                f"cargo-afl version must begin with {expected_afl!r}",
            )
            tools_ok = False
        if not _command_passed(rustc):
            fail("tool-versions", _command_failure_reason("rustc -vV", rustc))
            tools_ok = False

        if tools_ok:
            for target in selected:
                paths = _target_paths(output, target)
                target_report = {
                    "name": target,
                    "status": "running",
                    "build": None,
                    "seeds": [],
                    "replay_records": [],
                    "corpus_minimization": None,
                    "fuzz": None,
                    "afl_stats": None,
                    "findings": [],
                    "suggested_minimization_commands": None,
                }
                report["targets"].append(target_report)
                target_stage = f"target:{target}:prepare"
                stage = target_stage
                try:
                    paths["root"] = _validate_controlled_path(
                        output, paths["root"], "fuzz target evidence directory"
                    )
                    paths["root"].mkdir(parents=True)
                    target_stage = f"target:{target}:stage-seeds"
                    stage = target_stage
                    staged = stage_seeds(
                        root,
                        target,
                        paths["input"],
                        paths["corpus_input"],
                        output,
                    )
                    target_report["seeds"] = staged
                    reset_directory(paths["afl_output"], paths["root"])

                    target_stage = f"target:{target}:build"
                    stage = target_stage
                    build = run_controlled(
                        build_command(manifest, target),
                        root,
                        controlled_env,
                        paths["root"] / "build.log",
                        build_timeout_seconds,
                        evidence_root=output,
                    )
                    target_report["build"] = {**build, "harness": None}
                    if not _command_passed(build):
                        reason = _command_failure_reason(f"build {target}", build)
                        target_report["status"] = "fail"
                        target_report["failure"] = fail(target_stage, reason)
                        continue
                    harness = _harness_evidence(
                        paths["binary"], cargo_target_dir, output
                    )
                    target_report["build"]["harness"] = harness
                    target_report["suggested_minimization_commands"] = (
                        suggested_minimization_commands(
                            root,
                            paths["binary"],
                            [],
                            paths["root"],
                            output,
                            controlled_env,
                        )
                    )

                    target_stage = f"target:{target}:replay"
                    stage = target_stage
                    target_report["replay_records"] = _replay_seeds(
                        root,
                        paths["binary"],
                        paths["root"],
                        output,
                        controlled_env,
                        replay_timeout_seconds,
                        staged,
                    )
                    replay_ok = all(
                        case["status"] == "pass"
                        for case in target_report["replay_records"]
                    )
                    if not replay_ok:
                        reason = "one or more deterministic seed replays failed"
                        target_report["status"] = "fail"
                        target_report["failure"] = fail(target_stage, reason)
                        continue

                    target_stage = f"target:{target}:cmin"
                    stage = target_stage
                    minimization, reasons = run_corpus_minimization(
                        root,
                        paths["binary"],
                        paths["corpus_input"],
                        paths["root"],
                        output,
                        controlled_env,
                        cmin_timeout_seconds,
                    )
                    target_report["corpus_minimization"] = minimization
                    if reasons:
                        target_report["status"] = "fail"
                        target_report["failure"] = fail(target_stage, reasons[0])
                        if reasons[1:]:
                            target_report["additional_failures"] = [
                                fail(target_stage, reason) for reason in reasons[1:]
                            ]
                        continue

                    target_stage = f"target:{target}:fuzz"
                    stage = target_stage
                    fuzz = run_controlled(
                        fuzz_command(
                            paths["input"],
                            paths["afl_output"],
                            paths["binary"],
                            fuzz_seconds,
                        ),
                        root,
                        controlled_env,
                        paths["root"] / "fuzz.log",
                        fuzz_seconds + fuzz_timeout_slack_seconds,
                        evidence_root=output,
                    )
                    target_report["fuzz"] = fuzz
                    fuzz_failure = None
                    if not _command_passed(fuzz):
                        reason = _command_failure_reason(f"fuzz {target}", fuzz)
                        target_report["status"] = "fail"
                        fuzz_failure = fail(target_stage, reason)
                        target_report["failure"] = fuzz_failure
                    if fuzz["spawn_error"] is not None:
                        continue

                    target_stage = f"target:{target}:afl-evidence"
                    stage = target_stage
                    try:
                        findings = _afl_findings(paths["afl_output"], output)
                        target_report["findings"] = findings
                        target_report["suggested_minimization_commands"] = (
                            suggested_minimization_commands(
                                root,
                                paths["binary"],
                                findings,
                                paths["root"],
                                output,
                                controlled_env,
                            )
                        )
                        target_report["afl_stats"] = _afl_stats(
                            paths["afl_output"], output, fuzz_seconds
                        )
                        _validate_afl_finding_counts(
                            target_report["afl_stats"], findings
                        )
                    except Exception as error:
                        reason = f"{type(error).__name__}: {error}"
                        target_report["status"] = "fail"
                        evidence_failure = fail(target_stage, reason)
                        if fuzz_failure is None:
                            target_report["failure"] = evidence_failure
                        else:
                            target_report["additional_failures"] = [evidence_failure]
                        continue
                    if fuzz_failure is not None:
                        if findings:
                            reason = (
                                f"AFL retained {len(findings)} crash or hang finding(s)"
                            )
                            target_report.setdefault("additional_failures", []).append(
                                fail(target_stage, reason)
                            )
                        continue
                    if findings:
                        reason = (
                            f"AFL retained {len(findings)} crash or hang finding(s)"
                        )
                        target_report["status"] = "fail"
                        target_report["failure"] = fail(target_stage, reason)
                    else:
                        target_report["status"] = "pass"
                except Exception as error:
                    reason = f"{type(error).__name__}: {error}"
                    target_report["status"] = "fail"
                    target_report["failure"] = fail(target_stage, reason)
    except (KeyboardInterrupt, SystemExit) as error:
        interrupted = error
        fail(stage, f"{type(error).__name__}: {error}")
    except Exception as error:
        fail(stage, f"{type(error).__name__}: {error}")
    finally:
        try:
            sources_after = source_manifest(root)
            write_json(output / "sources-after.json", sources_after)
            sources_stable = (
                sources_before is not None
                and sources_before["sha256"] == sources_after["sha256"]
            )
            report["provenance"].update(
                {
                    "sources_after": "sources-after.json",
                    "source_sha256_after": sources_after["sha256"],
                    "sources_stable": sources_stable,
                }
            )
            if sources_before is None:
                fail("source-manifest", "the before-source manifest was not captured")
            elif not sources_stable:
                fail(
                    "source-stability",
                    "source files changed during the fuzz matrix",
                )
        except BaseException as error:
            if not isinstance(error, Exception) and interrupted is None:
                interrupted = error
            report["provenance"]["sources_stable"] = False
            report["provenance"]["sources_after_error"] = (
                f"{type(error).__name__}: {error}"[:4096]
            )
            fail(
                "source-manifest-after",
                f"{type(error).__name__}: {error}",
            )

        if cargo_configuration_before is not None:
            try:
                cargo_configuration_after = cargo_configuration_policy(
                    root, host_environment
                )
                cargo_configuration_stable = (
                    cargo_configuration_before == cargo_configuration_after
                )
                cargo_configuration = report["configuration"][
                    "cargo_configuration"
                ]
                cargo_configuration["after"] = cargo_configuration_after
                cargo_configuration["stable"] = cargo_configuration_stable
                if not cargo_configuration_stable:
                    fail(
                        "cargo-configuration-stability",
                        "Cargo configuration changed during the fuzz matrix",
                    )
            except BaseException as error:
                if not isinstance(error, Exception) and interrupted is None:
                    interrupted = error
                cargo_configuration = report["configuration"][
                    "cargo_configuration"
                ]
                cargo_configuration["stable"] = False
                cargo_configuration["after_error"] = (
                    f"{type(error).__name__}: {error}"[:4096]
                )
                fail(
                    "cargo-configuration-after",
                    f"{type(error).__name__}: {error}",
                )

        for target_report in report["targets"]:
            if target_report["status"] == "running":
                target_report["status"] = "fail"
                target_report["failure"] = fail(
                    f"target:{target_report['name']}",
                    "target did not reach a terminal status",
                )
        if not failures and len(report["targets"]) != len(selected):
            fail("matrix", "the selected target matrix did not run completely")
        report["status"] = "pass" if not failures else "fail"
        if failures:
            report["failure"] = failures[0]
            report["failures"] = failures
        write_json(output / "execution.json", report)

    if interrupted is not None:
        raise interrupted
    return report


def _positive_float(text):
    value = float(text)
    if value <= 0 or not math.isfinite(value):
        raise argparse.ArgumentTypeError("must be finite and positive")
    return value


def _positive_int(text):
    value = int(text)
    if value <= 0:
        raise argparse.ArgumentTypeError("must be positive")
    return value


def main():
    parser = argparse.ArgumentParser(
        description=__doc__,
        formatter_class=argparse.ArgumentDefaultsHelpFormatter,
    )
    parser.add_argument(
        "--target",
        dest="targets",
        action="append",
        choices=TARGETS,
        help="run one target; repeat to select more (default: all)",
    )
    parser.add_argument(
        "--output",
        type=Path,
        default=Path("target/fuzz-matrix"),
        help="controlled output directory under target/",
    )
    parser.add_argument(
        "--seconds-per-target",
        type=_positive_int,
        default=DEFAULT_FUZZ_SECONDS,
        help="AFL fuzz time for each target",
    )
    parser.add_argument(
        "--build-timeout-seconds",
        type=_positive_float,
        default=DEFAULT_BUILD_TIMEOUT_SECONDS,
    )
    parser.add_argument(
        "--replay-timeout-seconds",
        type=_positive_float,
        default=DEFAULT_REPLAY_TIMEOUT_SECONDS,
    )
    parser.add_argument(
        "--fuzz-timeout-slack-seconds",
        type=_positive_float,
        default=DEFAULT_FUZZ_TIMEOUT_SLACK_SECONDS,
        help="extra process deadline beyond AFL's own -V deadline",
    )
    parser.add_argument(
        "--cmin-timeout-seconds",
        type=_positive_float,
        default=DEFAULT_CMIN_TIMEOUT_SECONDS,
        help="process deadline for each target's cargo afl cmin run",
    )
    args = parser.parse_args()
    if sys.platform != "linux":
        parser.error("this runner requires Linux and AFL process-group control")
    root = Path(__file__).resolve().parent.parent
    try:
        report = run_matrix(
            root,
            args.output,
            targets=args.targets or TARGETS,
            fuzz_seconds=args.seconds_per_target,
            build_timeout_seconds=args.build_timeout_seconds,
            replay_timeout_seconds=args.replay_timeout_seconds,
            fuzz_timeout_slack_seconds=args.fuzz_timeout_slack_seconds,
            cmin_timeout_seconds=args.cmin_timeout_seconds,
        )
    except (OSError, RuntimeError, ValueError, subprocess.SubprocessError) as error:
        print(error, file=sys.stderr)
        return 1
    return 0 if report["status"] == "pass" else 1


if __name__ == "__main__":
    sys.exit(main())
