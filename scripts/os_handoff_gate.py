"""Prove the reachable, reproducible scalar handoff needed by Wizard's OS."""

import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import re
import shutil
import signal
import stat
import struct
import subprocess
import sys
import threading
import time
import tomllib


SCHEMA_VERSION = 1
DEFAULT_COMMAND_TIMEOUT_SECONDS = 900.0
DEFAULT_FETCH_TIMEOUT_SECONDS = 180.0
DEFAULT_RUN_TIMEOUT_SECONDS = 30.0
DEFAULT_LOG_LIMIT_BYTES = 4 * 1024 * 1024
TARGET_TRIPLE = "x86_64-unknown-none"
FIXTURE = (
    "crates/wizc/tests/fixtures/embedded/programs/artifact/"
    "compiler_vm_and_detached_runtime_agree_on_the_scalar_contract-01.wzi"
)
EXPECTED_OUTPUT = b"portable\n"
WITNESS_TEST_NAME = "allocation_only_adapter_runs_the_compiler_fixture"
CANONICAL_WITNESS_FIXTURE = r"""use wizc::interp::ModuleUnit;
use wizc::project;
use wizrt_target_witness::BufferPlatform;

const PORTABLE: &str = include_str!(
    "__FIXTURE__"
);

#[test]
fn allocation_only_adapter_runs_the_compiler_fixture() {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", PORTABLE.to_owned()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let units: Vec<ModuleUnit<'_>> = modules.iter().map(|module| module.unit()).collect();

    let mut expected = Vec::new();
    wizc::vm::run_main(
        &checked,
        &units,
        Vec::new(),
        wizc::interp::eval::TEST_SEED,
        &mut expected,
    )
    .unwrap();

    let bytes = wizc::artifact::build(&checked, &units).unwrap();
    let mut target = BufferPlatform::default();
    wizrt::run(&bytes, &mut target).unwrap();
    assert_eq!(target.stdout().as_bytes(), expected);
    assert_eq!(target.stdout(), "portable\n");
    assert_eq!(target.stderr(), "");
}
""".replace("__FIXTURE__", f"../../{FIXTURE.removeprefix('crates/')}")
HOST_TOOLING = frozenset({"cap-std", "libc", "rustix", "windows-sys", "wasmtime"})
HOST_BUDGET = {
    "wizc": HOST_TOOLING
    | {"wizrt", "serde", "serde_json", "unicode-width", "cranelift"},
    "wzi": HOST_TOOLING
    | {"wizc", "clap", "serde", "serde_json", "getrandom", "same-file"},
}
TARGET_DRIVER_ITEMS = (
    "pub struct Handle(pub u32);",
    "pub struct Ticket(pub u64);",
    """pub enum Request {
    Handles,
    RingIo,
    MonotonicTime,
    Spawn,
    Bootstrap,
}""",
    """pub enum RingOp {
    Read { handle: Handle, max: usize },
    Write { handle: Handle, data: Vec<u8> },
}""",
    """pub enum Completion {
    Read { ticket: Ticket, data: Vec<u8> },
    Written { ticket: Ticket, len: usize },
    Cancelled { ticket: Ticket },
    Failed { ticket: Ticket, kind: FailureKind },
}""",
    """pub enum FailureKind {
    PeerClosed,
    Exhausted,
    Other,
}""",
    """pub enum Fault {
    Unsupported(Request),
    UnknownHandle(Handle),
    UnknownTicket(Ticket),
    Busy(Handle),
    BadImage,
}""",
    """pub trait TargetDriver {
    type Error;

    fn stdout(&mut self, text: &str) -> Result<(), Self::Error>;
    fn stderr(&mut self, text: &str) -> Result<(), Self::Error>;

    fn close(&mut self, handle: Handle) -> Result<(), Fault>;
    fn submit(&mut self, op: RingOp) -> Result<Ticket, Fault>;
    fn complete(&mut self) -> Result<Option<Completion>, Fault>;
    fn cancel(&mut self, ticket: Ticket) -> Result<(), Fault>;
    fn monotonic(&mut self) -> Result<u64, Fault>;
    fn spawn(&mut self, image: &[u8]) -> Result<Handle, Fault>;
    fn bootstrap(&mut self) -> Result<Handle, Fault>;
}""",
)
TARGET_DRIVER_EXPORTS = frozenset(
    {
        "Completion",
        "FailureKind",
        "Fault",
        "Handle",
        "Request",
        "RingOp",
        "TargetDriver",
        "Ticket",
    }
)
WINDOWS_BOOTSTRAP = "--internal-windows-job-bootstrap"
ARTIFACT_MAGIC = b"WIZART\0\0"
ARTIFACT_MAJOR = 1
ARTIFACT_MINOR = 0
ARTIFACT_ABI = "wizzy.bytecode-v1"
RUNTIME_ABI = "wizzy.runtime-v1"
EFFECTS_ABI = "wizzy.effects-v1"
REVISION = re.compile(r"(?:[0-9a-f]{40}|[0-9a-f]{64})\Z")


class GateFailure(ValueError):
    pass


def sha256_bytes(data):
    return hashlib.sha256(data).hexdigest()


def sha256_file(path):
    digest = hashlib.sha256()
    with Path(path).open("rb") as source:
        for chunk in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def _atomic_bytes(path, data):
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    temporary = path.with_name(f".{path.name}.tmp-{os.getpid()}-{threading.get_ident()}")
    try:
        with temporary.open("xb") as output:
            output.write(data)
            output.flush()
            os.fsync(output.fileno())
        os.replace(temporary, path)
    finally:
        try:
            temporary.unlink()
        except FileNotFoundError:
            pass


def write_report(output, report):
    output = Path(output)
    encoded = (
        json.dumps(report, ensure_ascii=True, indent=2, sort_keys=True) + "\n"
    ).encode("utf-8")
    report_path = output / "execution.json"
    _atomic_bytes(report_path, encoded)
    digest = sha256_bytes(encoded)
    _atomic_bytes(
        output / "execution.sha256",
        f"{digest}  execution.json\n".encode("ascii"),
    )
    return digest


def validate_revision(revision):
    if not isinstance(revision, str) or REVISION.fullmatch(revision) is None:
        raise ValueError("revision must be a full lowercase Git object ID")
    return revision


def validate_ref(ref):
    if not isinstance(ref, str) or not ref.startswith(("refs/heads/", "refs/tags/")):
        raise ValueError("ref must be a fully qualified branch or tag ref")
    if "\0" in ref or "\n" in ref or "\r" in ref:
        raise ValueError("ref contains a forbidden control character")
    return ref


def validate_remote(remote):
    remote = os.fspath(remote)
    if not remote or remote.startswith("-") or any(character in remote for character in "\0\n\r"):
        raise ValueError("remote is invalid")
    return remote


def _is_link(path):
    path = Path(path)
    return path.is_symlink() or (hasattr(path, "is_junction") and path.is_junction())


def validate_output(root, output):
    root = Path(root).resolve()
    controlled_root = root / "target"
    output = Path(os.path.abspath(os.fspath(output)))
    try:
        relative = output.relative_to(controlled_root)
    except ValueError as error:
        raise ValueError("handoff evidence must be inside the repository target directory") from error
    if not relative.parts:
        raise ValueError("handoff evidence must not replace the repository target directory")
    if _is_link(controlled_root):
        raise ValueError("repository target directory must not be a link")
    current = controlled_root
    for part in relative.parts:
        current /= part
        if _is_link(current):
            raise ValueError("handoff evidence path must not contain a link")
    resolved = output.resolve()
    try:
        resolved.relative_to(controlled_root.resolve())
    except ValueError as error:
        raise ValueError("handoff evidence must resolve inside the repository target directory") from error
    return resolved


def reset_directory(path):
    path = Path(path)
    if _is_link(path):
        raise ValueError(f"refusing to replace linked directory: {path}")
    if path.exists():
        if not path.is_dir():
            raise ValueError(f"expected a directory: {path}")
        shutil.rmtree(path)
    path.mkdir(parents=True)


def _tool_prefix(tool):
    if isinstance(tool, (str, os.PathLike)):
        result = [os.fspath(tool)]
    else:
        result = [os.fspath(part) for part in tool]
    if not result or any(not part or "\0" in part for part in result):
        raise ValueError("tool command must contain nonempty arguments")
    return result


def _public_environment(environment):
    return {key: environment[key] for key in sorted(environment)}


def controlled_environment(
    environment,
    cargo_target_dir=None,
    source_date_epoch=None,
    cargo_home=None,
    cargo_offline=False,
    rustup_home=None,
):
    passthrough = (
        "APPDATA",
        "CARGO_HOME",
        "COMSPEC",
        "HOME",
        "LOCALAPPDATA",
        "PATH",
        "PATHEXT",
        "RUSTUP_HOME",
        "SSH_AUTH_SOCK",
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
            "CARGO_INCREMENTAL": "0",
            "CARGO_TERM_COLOR": "never",
            "GIT_TERMINAL_PROMPT": "0",
            "LANG": "C",
            "LC_ALL": "C",
            "NO_COLOR": "1",
            "RUST_BACKTRACE": "0",
            "TZ": "UTC",
        }
    )
    if cargo_target_dir is not None:
        result["CARGO_TARGET_DIR"] = str(Path(cargo_target_dir).resolve())
    if source_date_epoch is not None:
        result["SOURCE_DATE_EPOCH"] = str(source_date_epoch)
    if cargo_home is not None:
        result["CARGO_HOME"] = str(Path(cargo_home).resolve())
    if cargo_offline:
        result["CARGO_NET_OFFLINE"] = "true"
    if rustup_home is not None:
        result["RUSTUP_HOME"] = str(Path(rustup_home).resolve())
    return result


def _process_group_exists(group):
    try:
        os.killpg(group, 0)
        return True
    except ProcessLookupError:
        return False


def _signal_process_group(group, sent):
    try:
        os.killpg(group, sent)
    except ProcessLookupError:
        pass


class _WindowsJob:
    kill_on_close = 0x00002000
    process_set_quota = 0x0100
    process_terminate = 0x0001
    query_limited = 0x1000
    synchronize = 0x00100000
    wait_timeout = 0x102
    active_process_zero = 4
    associate_completion_port = 7
    wait_timeout_error = 258

    def __init__(self):
        if os.name != "nt":
            raise OSError("Windows job objects are unavailable on this platform")

        import ctypes
        from ctypes import wintypes

        class BasicLimitInformation(ctypes.Structure):
            _fields_ = (
                ("per_process_user_time_limit", ctypes.c_int64),
                ("per_job_user_time_limit", ctypes.c_int64),
                ("limit_flags", wintypes.DWORD),
                ("minimum_working_set_size", ctypes.c_size_t),
                ("maximum_working_set_size", ctypes.c_size_t),
                ("active_process_limit", wintypes.DWORD),
                ("affinity", ctypes.c_size_t),
                ("priority_class", wintypes.DWORD),
                ("scheduling_class", wintypes.DWORD),
            )

        class IoCounters(ctypes.Structure):
            _fields_ = tuple(
                (name, ctypes.c_uint64)
                for name in (
                    "read_operations",
                    "write_operations",
                    "other_operations",
                    "read_bytes",
                    "write_bytes",
                    "other_bytes",
                )
            )

        class ExtendedLimitInformation(ctypes.Structure):
            _fields_ = (
                ("basic", BasicLimitInformation),
                ("io", IoCounters),
                ("process_memory_limit", ctypes.c_size_t),
                ("job_memory_limit", ctypes.c_size_t),
                ("peak_process_memory_used", ctypes.c_size_t),
                ("peak_job_memory_used", ctypes.c_size_t),
            )

        class BasicAccountingInformation(ctypes.Structure):
            _fields_ = (
                ("total_user_time", ctypes.c_int64),
                ("total_kernel_time", ctypes.c_int64),
                ("this_period_total_user_time", ctypes.c_int64),
                ("this_period_total_kernel_time", ctypes.c_int64),
                ("total_page_fault_count", wintypes.DWORD),
                ("total_processes", wintypes.DWORD),
                ("active_processes", wintypes.DWORD),
                ("total_terminated_processes", wintypes.DWORD),
            )

        class AssociateCompletionPort(ctypes.Structure):
            _fields_ = (
                ("completion_key", ctypes.c_void_p),
                ("completion_port", wintypes.HANDLE),
            )

        class ProcessIdList(ctypes.Structure):
            _fields_ = (
                ("assigned", wintypes.DWORD),
                ("listed", wintypes.DWORD),
                ("process_ids", ctypes.c_size_t * 256),
            )

        kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
        self._ctypes = ctypes
        self._id_list_type = ProcessIdList
        self._wait = kernel32.WaitForSingleObject
        self._wait.argtypes = (wintypes.HANDLE, wintypes.DWORD)
        self._wait.restype = wintypes.DWORD
        self._query_image = kernel32.QueryFullProcessImageNameW
        self._query_image.argtypes = (
            wintypes.HANDLE,
            wintypes.DWORD,
            wintypes.LPWSTR,
            ctypes.POINTER(wintypes.DWORD),
        )
        self._query_image.restype = wintypes.BOOL
        self._accounting_type = BasicAccountingInformation
        self._close_handle = kernel32.CloseHandle
        self._close_handle.argtypes = (wintypes.HANDLE,)
        self._close_handle.restype = wintypes.BOOL
        self._open_process = kernel32.OpenProcess
        self._open_process.argtypes = (wintypes.DWORD, wintypes.BOOL, wintypes.DWORD)
        self._open_process.restype = wintypes.HANDLE
        self._assign = kernel32.AssignProcessToJobObject
        self._assign.argtypes = (wintypes.HANDLE, wintypes.HANDLE)
        self._assign.restype = wintypes.BOOL
        self._query = kernel32.QueryInformationJobObject
        self._query.argtypes = (
            wintypes.HANDLE,
            wintypes.INT,
            wintypes.LPVOID,
            wintypes.DWORD,
            wintypes.LPVOID,
        )
        self._query.restype = wintypes.BOOL
        self._terminate = kernel32.TerminateJobObject
        self._terminate.argtypes = (wintypes.HANDLE, wintypes.UINT)
        self._terminate.restype = wintypes.BOOL
        create = kernel32.CreateJobObjectW
        create.argtypes = (wintypes.LPVOID, wintypes.LPCWSTR)
        create.restype = wintypes.HANDLE
        set_information = kernel32.SetInformationJobObject
        set_information.argtypes = (
            wintypes.HANDLE,
            wintypes.INT,
            wintypes.LPVOID,
            wintypes.DWORD,
        )
        set_information.restype = wintypes.BOOL

        create_port = kernel32.CreateIoCompletionPort
        create_port.argtypes = (
            wintypes.HANDLE,
            wintypes.HANDLE,
            ctypes.c_size_t,
            wintypes.DWORD,
        )
        create_port.restype = wintypes.HANDLE
        self._dequeue = kernel32.GetQueuedCompletionStatus
        self._dequeue.argtypes = (
            wintypes.HANDLE,
            ctypes.POINTER(wintypes.DWORD),
            ctypes.POINTER(ctypes.c_size_t),
            ctypes.POINTER(ctypes.c_void_p),
            wintypes.DWORD,
        )
        self._dequeue.restype = wintypes.BOOL

        self._port = None
        self._handle = create(None, None)
        if not self._handle:
            self._raise_last_error("CreateJobObjectW")
        self._port = create_port(wintypes.HANDLE(-1), None, 0, 1)
        if not self._port:
            error = ctypes.get_last_error()
            self.close()
            raise OSError(error, "CreateIoCompletionPort failed")
        association = AssociateCompletionPort(None, self._port)
        if not set_information(
            self._handle,
            self.associate_completion_port,
            ctypes.byref(association),
            ctypes.sizeof(association),
        ):
            error = ctypes.get_last_error()
            self.close()
            raise OSError(error, "SetInformationJobObject failed")
        limits = ExtendedLimitInformation()
        limits.basic.limit_flags = self.kill_on_close
        if not set_information(
            self._handle,
            9,
            ctypes.byref(limits),
            ctypes.sizeof(limits),
        ):
            error = ctypes.get_last_error()
            self.close()
            raise OSError(error, "SetInformationJobObject failed")

    def _raise_last_error(self, operation):
        error = self._ctypes.get_last_error()
        raise OSError(error, f"{operation} failed")

    def assign(self, process_id):
        access = self.process_set_quota | self.process_terminate
        process = self._open_process(access, False, process_id)
        if not process:
            self._raise_last_error("OpenProcess")
        try:
            if not self._assign(self._handle, process):
                self._raise_last_error("AssignProcessToJobObject")
        finally:
            self._close_handle(process)

    def active_processes(self):
        accounting = self._accounting_type()
        if not self._query(
            self._handle,
            1,
            self._ctypes.byref(accounting),
            self._ctypes.sizeof(accounting),
            None,
        ):
            self._raise_last_error("QueryInformationJobObject")
        return accounting.active_processes

    def wait_until_empty(self, timeout_seconds):
        if self.active_processes() == 0:
            return True
        ctypes = self._ctypes
        message = ctypes.c_uint32()
        key = ctypes.c_size_t()
        overlapped = ctypes.c_void_p()
        deadline = time.monotonic() + timeout_seconds
        while True:
            remaining = max(0, int((deadline - time.monotonic()) * 1000))
            if not self._dequeue(
                self._port,
                ctypes.byref(message),
                ctypes.byref(key),
                ctypes.byref(overlapped),
                remaining,
            ):
                if ctypes.get_last_error() == self.wait_timeout_error:
                    return self.active_processes() == 0
                self._raise_last_error("GetQueuedCompletionStatus")
            if message.value == self.active_process_zero and self.active_processes() == 0:
                return True

    def live_processes(self):
        if self.active_processes() == 0:
            return []
        ctypes = self._ctypes
        listing = self._id_list_type()
        if not self._query(
            self._handle, 3, ctypes.byref(listing), ctypes.sizeof(listing), None
        ):
            self._raise_last_error("QueryInformationJobObject")
        live = []
        for process_id in listing.process_ids[: listing.listed]:
            process = self._open_process(self.query_limited | self.synchronize, False, process_id)
            if not process:
                error = ctypes.get_last_error()
                if error != 87:
                    live.append({"pid": process_id, "image": None, "open_error": error})
                continue
            try:
                if self._wait(process, 0) == self.wait_timeout:
                    live.append({"pid": process_id, "image": self._image(process)})
            finally:
                self._close_handle(process)
        return live

    def _image(self, process):
        ctypes = self._ctypes
        size = ctypes.c_uint32(1024)
        buffer = ctypes.create_unicode_buffer(size.value)
        if not self._query_image(process, 0, buffer, ctypes.byref(size)):
            return None
        return Path(buffer.value).name

    def terminate(self):
        if not self._terminate(self._handle, 1):
            self._raise_last_error("TerminateJobObject")

    def close(self):
        port = getattr(self, "_port", None)
        self._port = None
        if port:
            self._close_handle(port)
        if getattr(self, "_handle", None):
            handle = self._handle
            self._handle = None
            if not self._close_handle(handle):
                self._raise_last_error("CloseHandle")


def _windows_bootstrap(arguments):
    release = Path(arguments[0])
    command = arguments[1:]
    if not command:
        return 127
    while True:
        try:
            admitted = release.read_bytes()
        except FileNotFoundError:
            time.sleep(0.005)
            continue
        if admitted != b"run":
            return 127
        break
    try:
        release.unlink()
    except FileNotFoundError:
        pass
    try:
        return subprocess.run(command, stdin=subprocess.DEVNULL, check=False).returncode
    except (OSError, subprocess.SubprocessError) as error:
        print(f"controlled command could not start: {error}", file=sys.stderr)
        return 127


def _start_windows_job_process(argv, cwd, environment, stdout, stderr, release):
    job = _WindowsJob()
    process = None
    try:
        process = subprocess.Popen(
            [sys.executable, str(Path(__file__).resolve()), WINDOWS_BOOTSTRAP, str(release), *argv],
            cwd=cwd,
            env=environment,
            stdin=subprocess.DEVNULL,
            stdout=stdout,
            stderr=stderr,
            creationflags=getattr(subprocess, "CREATE_NEW_PROCESS_GROUP", 0),
        )
        job.assign(process.pid)
        _atomic_bytes(release, b"run")
        return process, job
    except BaseException:
        if process is not None and process.poll() is None:
            process.kill()
            process.wait()
        job.close()
        raise


def _stop_windows_job(process, job, grace_seconds):
    try:
        os.kill(process.pid, signal.CTRL_BREAK_EVENT)
    except (OSError, ProcessLookupError):
        pass
    if job.wait_until_empty(grace_seconds):
        if process.poll() is None:
            process.wait()
        return False
    job.terminate()
    if not job.wait_until_empty(10):
        raise OSError("Windows job did not terminate within ten seconds")
    if process.poll() is None:
        process.wait(timeout=10)
    return True


def _force_stop_process_tree(process, windows_job=None):
    if os.name == "nt":
        if windows_job is None:
            raise OSError("Windows process tree has no job object")
        windows_job.terminate()
    else:
        try:
            os.killpg(process.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
    if process.poll() is None:
        try:
            process.wait(timeout=10)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait(timeout=10)


def _stop_process_tree(process, grace_seconds, windows_job=None):
    if os.name == "nt":
        if windows_job is None:
            raise OSError("Windows process tree has no job object")
        return _stop_windows_job(process, windows_job, grace_seconds)
    _signal_process_group(process.pid, signal.SIGTERM)
    deadline = time.monotonic() + grace_seconds
    while time.monotonic() < deadline:
        if process.poll() is not None and not _process_group_exists(process.pid):
            return False
        time.sleep(0.01)
    forced = _process_group_exists(process.pid)
    if forced:
        _signal_process_group(process.pid, signal.SIGKILL)
    if process.poll() is None:
        process.wait()
    return forced


def _drain(stream, temporary, limit, state):
    retained = 0
    total = 0
    try:
        with temporary.open("xb") as output:
            while True:
                chunk = stream.read(64 * 1024)
                if not chunk:
                    break
                total += len(chunk)
                keep = chunk[: max(0, limit - retained)]
                if keep:
                    output.write(keep)
                    retained += len(keep)
            output.flush()
            os.fsync(output.fileno())
    except BaseException as error:
        state["stream_error"] = f"{type(error).__name__}: {error}"
    finally:
        state.update(total_bytes=total, truncated=total > retained)


def _captured(path, state):
    path = Path(path)
    data = path.read_bytes()
    return {
        "bytes": len(data),
        "sha256": sha256_bytes(data),
        "stream_error": state.get("stream_error"),
        "total_bytes": state.get("total_bytes", len(data)),
        "truncated": state.get("truncated", False),
    }


def run_controlled(
    argv,
    cwd,
    environment,
    stdout_path,
    stderr_path,
    timeout_seconds,
    log_limit_bytes=DEFAULT_LOG_LIMIT_BYTES,
    termination_grace_seconds=0.5,
):
    if timeout_seconds <= 0 or not math.isfinite(timeout_seconds):
        raise ValueError("timeout_seconds must be finite and positive")
    if termination_grace_seconds <= 0 or not math.isfinite(termination_grace_seconds):
        raise ValueError("termination_grace_seconds must be finite and positive")
    if type(log_limit_bytes) is not int or log_limit_bytes <= 0:
        raise ValueError("log_limit_bytes must be a positive integer")

    argv = [os.fspath(part) for part in argv]
    stdout_path = Path(stdout_path)
    stderr_path = Path(stderr_path)
    stdout_path.parent.mkdir(parents=True, exist_ok=True)
    stderr_path.parent.mkdir(parents=True, exist_ok=True)
    stdout_temporary = stdout_path.with_name(f".{stdout_path.name}.tmp-{os.getpid()}")
    stderr_temporary = stderr_path.with_name(f".{stderr_path.name}.tmp-{os.getpid()}")
    for path in (stdout_temporary, stderr_temporary):
        try:
            path.unlink()
        except FileNotFoundError:
            pass

    started = time.monotonic()
    process = None
    windows_job = None
    release = None
    stdout_thread = None
    stderr_thread = None
    spawn_error = None
    control_error = None
    timed_out = False
    cleanup_required = False
    forced_cleanup = False
    live_processes = []
    job_active = 0
    stdout_state = {}
    stderr_state = {}
    try:
        if os.name == "nt":
            release = stdout_path.parent / (
                f".job-release-{os.getpid()}-{threading.get_ident()}-{os.urandom(8).hex()}"
            )
            process, windows_job = _start_windows_job_process(
                argv,
                cwd,
                environment,
                subprocess.PIPE,
                subprocess.PIPE,
                release,
            )
        else:
            process = subprocess.Popen(
                argv,
                cwd=cwd,
                env=environment,
                stdin=subprocess.DEVNULL,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                start_new_session=True,
            )
        stdout_thread = threading.Thread(
            target=_drain,
            args=(process.stdout, stdout_temporary, log_limit_bytes, stdout_state),
        )
        stderr_thread = threading.Thread(
            target=_drain,
            args=(process.stderr, stderr_temporary, log_limit_bytes, stderr_state),
        )
        stdout_thread.start()
        stderr_thread.start()
        try:
            process.wait(timeout=timeout_seconds)
        except subprocess.TimeoutExpired:
            timed_out = True
            cleanup_required = True
            forced_cleanup = _stop_process_tree(
                process, termination_grace_seconds, windows_job
            )
        else:
            live_processes = windows_job.live_processes() if windows_job is not None else []
            if live_processes:
                cleanup_required = True
                forced_cleanup = _stop_process_tree(
                    process, termination_grace_seconds, windows_job
                )
            elif windows_job is not None:
                if not windows_job.wait_until_empty(termination_grace_seconds):
                    cleanup_required = True
                    live_processes = windows_job.live_processes()
                    forced_cleanup = _stop_process_tree(
                        process, termination_grace_seconds, windows_job
                    )
            elif _process_group_exists(process.pid):
                cleanup_required = True
                forced_cleanup = _stop_process_tree(process, termination_grace_seconds)
        stdout_thread.join(timeout=termination_grace_seconds + 10)
        stderr_thread.join(timeout=termination_grace_seconds + 10)
        if stdout_thread.is_alive() or stderr_thread.is_alive():
            if process.poll() is None:
                cleanup_required = True
                forced_cleanup = (
                    _stop_process_tree(process, termination_grace_seconds, windows_job)
                    or forced_cleanup
                )
            process.stdout.close()
            process.stderr.close()
            stdout_thread.join(timeout=1)
            stderr_thread.join(timeout=1)
            forced_cleanup = True
    except (OSError, subprocess.SubprocessError) as error:
        message = f"{type(error).__name__}: {error}"
        if process is None:
            spawn_error = message
        else:
            control_error = message
            cleanup_required = True
            try:
                forced_cleanup = (
                    _stop_process_tree(process, termination_grace_seconds, windows_job)
                    or forced_cleanup
                )
            except (OSError, subprocess.SubprocessError) as cleanup_error:
                control_error += (
                    f"; cleanup failed: {type(cleanup_error).__name__}: {cleanup_error}"
                )
                try:
                    _force_stop_process_tree(process, windows_job)
                    forced_cleanup = True
                except (OSError, subprocess.SubprocessError) as force_error:
                    control_error += (
                        "; forced cleanup failed: "
                        f"{type(force_error).__name__}: {force_error}"
                    )
            for thread in (stdout_thread, stderr_thread):
                if thread is not None:
                    thread.join(timeout=termination_grace_seconds + 10)
    except BaseException as error:
        if process is not None:
            try:
                _force_stop_process_tree(process, windows_job)
            except (OSError, subprocess.SubprocessError) as cleanup_error:
                error.add_note(
                    "controlled process cleanup failed: "
                    f"{type(cleanup_error).__name__}: {cleanup_error}"
                )
        for thread in (stdout_thread, stderr_thread):
            if thread is not None:
                thread.join(timeout=termination_grace_seconds + 10)
        raise
    finally:
        if windows_job is not None:
            try:
                active = windows_job.active_processes()
                if active != 0:
                    cleanup_required = True
                    job_active = active
                    live_processes = live_processes or windows_job.live_processes()
                    windows_job.terminate()
                    forced_cleanup = True
                    if not windows_job.wait_until_empty(10):
                        raise OSError("Windows job did not close within ten seconds")
            except OSError as error:
                detail = f"{type(error).__name__}: {error}"
                control_error = f"{control_error}; {detail}" if control_error else detail
            finally:
                try:
                    windows_job.close()
                except OSError as error:
                    detail = f"{type(error).__name__}: {error}"
                    control_error = f"{control_error}; {detail}" if control_error else detail
        if release is not None:
            try:
                release.unlink()
            except FileNotFoundError:
                pass
        for stream in (
            process.stdout if process is not None else None,
            process.stderr if process is not None else None,
        ):
            if stream is not None:
                try:
                    stream.close()
                except OSError:
                    pass

    if not stdout_temporary.exists():
        stdout_temporary.write_bytes(b"")
    if not stderr_temporary.exists():
        stderr_temporary.write_bytes(b"")
    os.replace(stdout_temporary, stdout_path)
    os.replace(stderr_temporary, stderr_path)
    return {
        "argv": argv,
        "cwd": str(Path(cwd).resolve()),
        "control_error": control_error,
        "exit_code": process.returncode if process is not None else None,
        "forced_process_tree_cleanup": forced_cleanup,
        "job_active_processes": job_active,
        "live_processes": live_processes,
        "process_tree_cleanup_required": cleanup_required,
        "seconds": round(time.monotonic() - started, 3),
        "spawn_error": spawn_error,
        "stderr": _captured(stderr_path, stderr_state),
        "stdout": _captured(stdout_path, stdout_state),
        "termination_signal": (
            -process.returncode
            if process is not None and process.returncode is not None and process.returncode < 0
            else None
        ),
        "timed_out": timed_out,
    }


def _require_success(run, label, stderr=b""):
    _require_completed(run, label)
    if run["exit_code"] != 0:
        tail = stderr[-400:].decode("utf-8", "replace").strip()
        raise GateFailure(
            f"{label} exited with status {run['exit_code']}" + (f": {tail}" if tail else "")
        )


def _describe_live(live_processes, job_active):
    parts = []
    if job_active:
        parts.append(f"job reported {job_active} active")
    for item in live_processes:
        part = f"pid {item['pid']} image {item['image']}"
        if item.get("open_error") is not None:
            part += f" OpenProcess error {item['open_error']}"
        parts.append(part)
    return ": " + "; ".join(parts) if parts else ""


def _require_completed(run, label):
    if run["spawn_error"] is not None:
        raise GateFailure(f"{label} could not start: {run['spawn_error']}")
    if run.get("control_error") is not None:
        raise GateFailure(f"{label} process control failed: {run['control_error']}")
    if run["timed_out"]:
        raise GateFailure(f"{label} timed out")
    if run["stdout"]["truncated"] or run["stderr"]["truncated"]:
        raise GateFailure(f"{label} exceeded the retained log bound")
    for stream in ("stdout", "stderr"):
        if run[stream]["stream_error"] is not None:
            raise GateFailure(
                f"{label} {stream} capture failed: {run[stream]['stream_error']}"
            )
    if run["process_tree_cleanup_required"]:
        raise GateFailure(
            f"{label} left a process tree that required cleanup"
            + _describe_live(run["live_processes"], run.get("job_active_processes", 0))
        )
    if run["forced_process_tree_cleanup"]:
        raise GateFailure(f"{label} left a process tree that required forced cleanup")


def _parse_remote_resolution(output, ref, revision):
    direct = None
    peeled = None
    for raw_line in output.decode("utf-8", errors="strict").splitlines():
        fields = raw_line.split("\t")
        if len(fields) != 2 or REVISION.fullmatch(fields[0]) is None:
            raise GateFailure("git ls-remote returned malformed output")
        if fields[1] == ref:
            if direct is not None:
                raise GateFailure("remote returned the requested ref more than once")
            direct = fields[0]
        elif fields[1] == f"{ref}^{{}}":
            if peeled is not None:
                raise GateFailure("remote returned the peeled ref more than once")
            peeled = fields[0]
        else:
            raise GateFailure(f"remote returned an unexpected ref: {fields[1]}")
    if direct is None:
        raise GateFailure(f"remote does not advertise {ref}")
    resolved = peeled or direct
    if resolved != revision:
        raise GateFailure(
            f"remote ref resolves to {resolved}, not requested revision {revision}"
        )
    return {"advertised_object": direct, "peeled_object": peeled, "resolved_revision": resolved}


def _tool_release(output, tool):
    releases = [
        line.removeprefix("release:").strip()
        for line in output.splitlines()
        if line.startswith("release:")
    ]
    if len(releases) != 1 or not releases[0]:
        raise GateFailure(f"{tool} must report exactly one nonempty release field")
    return releases[0]


def _runtime_tokens(source, code):
    tokens = {}
    for name in ("ARTIFACT_ABI", "RUNTIME_ABI", "EFFECTS_ABI"):
        matches = list(
            re.finditer(
                rf'^pub const {name}: &str = "(?P<value>[^"\r\n]+)";\s*$',
                code,
                re.MULTILINE,
            )
        )
        if len(matches) != 1:
            raise GateFailure(f"wizrt does not declare {name} canonically")
        value = source[matches[0].start("value") : matches[0].end("value")]
        if re.fullmatch(r"[A-Za-z0-9._-]+", value) is None:
            raise GateFailure(f"wizrt does not declare {name} canonically")
        tokens[name] = value
    expected = {
        "ARTIFACT_ABI": ARTIFACT_ABI,
        "RUNTIME_ABI": RUNTIME_ABI,
        "EFFECTS_ABI": EFFECTS_ABI,
    }
    if tokens != expected:
        raise GateFailure(f"wizrt ABI tokens do not match the version-one handoff: {tokens}")
    return tokens


def _rust_without_comments(source):
    output = []
    index = 0
    block_depth = 0
    line_comment = False
    string = False
    escaped = False
    raw_end = None
    while index < len(source):
        if line_comment:
            if source[index] == "\n":
                line_comment = False
                output.append("\n")
            else:
                output.append(" ")
            index += 1
            continue
        if block_depth:
            if source.startswith("/*", index):
                output.extend((" ", " "))
                block_depth += 1
                index += 2
            elif source.startswith("*/", index):
                output.extend((" ", " "))
                block_depth -= 1
                index += 2
            else:
                output.append("\n" if source[index] == "\n" else " ")
                index += 1
            continue
        if raw_end is not None:
            if source.startswith(raw_end, index):
                output.extend(raw_end)
                index += len(raw_end)
                raw_end = None
            else:
                output.append("\n" if source[index] == "\n" else " ")
                index += 1
            continue
        if string:
            character = source[index]
            output.append(character if character == '"' and not escaped else ("\n" if character == "\n" else " "))
            index += 1
            if escaped:
                escaped = False
            elif character == "\\":
                escaped = True
            elif character == '"':
                string = False
            continue
        raw = re.match(r'(?:br|cr|r)(#{0,255})"', source[index:])
        if raw is not None:
            opening = raw.group(0)
            raw_end = '"' + raw.group(1)
            output.extend(opening)
            index += len(opening)
        elif character := re.match(
            r"(?:b)?'(?:\\(?:.|x[0-9A-Fa-f]{2}|u\{[0-9A-Fa-f_]+\})|[^\\'\r\n])'",
            source[index:],
        ):
            literal = character.group(0)
            output.append(literal[0])
            output.extend(" " for _ in literal[1:-1])
            output.append(literal[-1])
            index += len(literal)
        elif source.startswith("//", index):
            output.extend((" ", " "))
            line_comment = True
            index += 2
        elif source.startswith("/*", index):
            output.extend((" ", " "))
            block_depth = 1
            index += 2
        else:
            character = source[index]
            output.append(character)
            string = character == '"'
            index += 1
    if block_depth:
        raise GateFailure("target-witness test contains an unterminated block comment")
    if string or raw_end is not None:
        raise GateFailure("target-witness test contains an unterminated string literal")
    return "".join(output)


def _verify_witness_fixture(source):
    if source != CANONICAL_WITNESS_FIXTURE:
        raise GateFailure(
            "target-witness test must be the complete canonical compiler/runtime fixture"
        )


def _dependency_tables(document, prefix=""):
    if not isinstance(document, dict):
        return
    for key, value in document.items():
        location = f"{prefix}.{key}" if prefix else key
        if key in ("dependencies", "build-dependencies"):
            if not isinstance(value, dict):
                raise GateFailure(f"{location} must be a dependency table")
            yield location, value
        elif isinstance(value, dict):
            yield from _dependency_tables(value, location)


def _reject_manifest_target_controls(document, package, label):
    automatic = {
        "autolib",
        "autobins",
        "autoexamples",
        "autotests",
        "autobenches",
    }
    configured = sorted(automatic.intersection(package))
    if configured:
        raise GateFailure(
            f"{label} must use Cargo's canonical target discovery; remove {configured[0]}"
        )
    explicit = sorted({"lib", "bin", "example", "test", "bench"}.intersection(document))
    if explicit:
        raise GateFailure(
            f"{label} must not configure an explicit {explicit[0]} target"
        )
    if "build" in package:
        raise GateFailure(
            f"{label} must not configure a host build script through package.build"
        )


def _effective_dependency(source_root, manifest_path, table_name, dependencies, alias):
    specification = dependencies[alias]
    base = manifest_path.parent
    if isinstance(specification, dict) and specification.get("workspace") is True:
        if set(specification) != {"workspace"}:
            raise GateFailure(f"{table_name}.{alias} has unsupported workspace overrides")
        workspace = tomllib.loads((source_root / "Cargo.toml").read_text(encoding="utf-8"))
        workspace_dependencies = workspace.get("workspace", {}).get("dependencies", {})
        if not isinstance(workspace_dependencies, dict) or alias not in workspace_dependencies:
            raise GateFailure(f"workspace.dependencies does not define {alias}")
        specification = workspace_dependencies[alias]
        base = source_root
    return specification, base


def _resolved_manifest_dependency(
    source_root, manifest_path, document, table_name, alias, expected_package, expected_path
):
    dependencies = document.get(table_name, {})
    if not isinstance(dependencies, dict) or alias not in dependencies:
        raise GateFailure(f"{manifest_path.name} must declare {table_name}.{alias}")
    specification, base = _effective_dependency(
        source_root, manifest_path, table_name, dependencies, alias
    )
    if not isinstance(specification, dict):
        raise GateFailure(f"{table_name}.{alias} must be a local path dependency")
    if not set(specification).issubset({"package", "path", "version"}):
        raise GateFailure(f"{table_name}.{alias} has unsupported dependency controls")
    if specification.get("package", alias) != expected_package:
        raise GateFailure(f"{table_name}.{alias} resolves to the wrong package")
    path = specification.get("path")
    if not isinstance(path, str):
        raise GateFailure(f"{table_name}.{alias} must resolve through a local path")
    resolved = (base / path).resolve()
    if resolved != (source_root / expected_path).resolve():
        raise GateFailure(f"{table_name}.{alias} resolves to the wrong manifest path")


def _verify_host_budget(source_root):
    for crate, allowed in HOST_BUDGET.items():
        manifest = source_root / "crates" / crate / "Cargo.toml"
        if not manifest.is_file() or _is_link(manifest):
            raise GateFailure(f"host-tooling manifest is missing or linked: {crate}")
        document = tomllib.loads(manifest.read_text(encoding="utf-8"))
        for location, table in _dependency_tables(document):
            for alias in table:
                specification, _ = _effective_dependency(
                    source_root, manifest, location, table, alias
                )
                name = alias
                if isinstance(specification, dict):
                    name = specification.get("package", alias)
                if name not in allowed:
                    raise GateFailure(
                        f"{crate} {location} depends on {name}, outside the host-tooling budget"
                    )


def _compact(code):
    return "".join(code.split())


def _verify_target_driver_contract(driver_code, library_code):
    compact = _compact(driver_code)
    for item in TARGET_DRIVER_ITEMS:
        if _compact(item) not in compact:
            name = re.split(r"[{(]", item)[0].strip()
            raise GateFailure(f"wizrt driver.rs does not declare the closed contract item: {name}")
    exported = re.search(r"^pub use driver::\{([^}]*)\};", library_code, re.MULTILINE)
    names = {name.strip() for name in exported.group(1).split(",")} - {""} if exported else set()
    if names != TARGET_DRIVER_EXPORTS:
        raise GateFailure("wizrt lib.rs does not re-export exactly the TargetDriver contract")
    if re.search(r"^mod driver;\s*$", library_code, re.MULTILINE) is None:
        raise GateFailure("wizrt lib.rs must declare the private driver module")


def _top_level(code, position):
    depth = 0
    for character in code[:position]:
        depth += {"{": 1, "}": -1}.get(character, 0)
    return depth == 0


def _strict_json(data, label):
    def unique_object(pairs):
        result = {}
        for key, value in pairs:
            if key in result:
                raise GateFailure(f"{label} contains a duplicate JSON key: {key}")
            result[key] = value
        return result

    try:
        text = data.decode("utf-8", errors="strict")
        return json.loads(text, object_pairs_hook=unique_object)
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        raise GateFailure(f"{label} is not canonical JSON: {error}") from error


def _cargo_dependency_graph(source_root, document):
    if not isinstance(document, dict) or document.get("version") != 1:
        raise GateFailure("cargo metadata did not return format version 1")
    packages = document.get("packages")
    resolve = document.get("resolve")
    if not isinstance(packages, list) or not isinstance(resolve, dict):
        raise GateFailure("cargo metadata omitted its resolved package graph")
    nodes = resolve.get("nodes")
    if not isinstance(nodes, list):
        raise GateFailure("cargo metadata omitted its resolved dependency nodes")

    expected_manifests = {
        "wizrt": "crates/wizrt/Cargo.toml",
        "wizrun": "crates/wizrun/Cargo.toml",
        "wizrt-target-witness": "crates/wizrt-target-witness/Cargo.toml",
        "wizc": "crates/wizc/Cargo.toml",
    }
    package_ids = {}
    for name, relative in expected_manifests.items():
        manifest = (source_root / relative).resolve()
        matches = []
        for package in packages:
            if not isinstance(package, dict):
                raise GateFailure("cargo metadata contains a malformed package")
            try:
                candidate = Path(package["manifest_path"]).resolve()
            except (KeyError, TypeError):
                raise GateFailure("cargo metadata package omitted its manifest path") from None
            if candidate == manifest:
                matches.append(package)
        if len(matches) != 1 or matches[0].get("name") != name:
            raise GateFailure(f"cargo metadata did not resolve the canonical {name} package")
        targets = matches[0].get("targets")
        if not isinstance(targets, list):
            raise GateFailure(f"cargo metadata omitted the {name} targets")
        if name in {"wizrt", "wizrun", "wizrt-target-witness"}:
            for target in targets:
                if not isinstance(target, dict) or not isinstance(target.get("kind"), list):
                    raise GateFailure(f"cargo metadata contains a malformed {name} target")
                if "custom-build" in target["kind"]:
                    raise GateFailure(f"cargo metadata resolved a host build script for {name}")
        target_specs = {
            "wizrt": [
                ("wizrt", "lib", "lib", "crates/wizrt/src/lib.rs"),
            ],
            "wizrun": [
                ("wizrun", "bin", "bin", "crates/wizrun/src/main.rs"),
            ],
            "wizrt-target-witness": [
                (
                    "wizrt_target_witness",
                    "lib",
                    "lib",
                    "crates/wizrt-target-witness/src/lib.rs",
                ),
                (
                    "fixture",
                    "test",
                    "bin",
                    "crates/wizrt-target-witness/tests/fixture.rs",
                ),
            ],
        }
        for target_name, kind, crate_type, source in target_specs.get(name, []):
            named = [target for target in targets if target.get("name") == target_name]
            if len(named) != 1:
                raise GateFailure(
                    f"cargo metadata did not resolve the canonical {name} {kind} target"
                )
            target = named[0]
            try:
                target_source = Path(target["src_path"]).resolve()
            except (KeyError, TypeError):
                raise GateFailure(
                    f"cargo metadata omitted the canonical {name} {kind} target source"
                ) from None
            if (
                target.get("kind") != [kind]
                or target.get("crate_types") != [crate_type]
                or target_source != (source_root / source).resolve()
            ):
                raise GateFailure(
                    f"cargo metadata redirected the canonical {name} {kind} target"
                )
        package_id = matches[0].get("id")
        if not isinstance(package_id, str) or not package_id:
            raise GateFailure(f"cargo metadata omitted the {name} package ID")
        package_ids[name] = package_id

    node_by_id = {}
    for node in nodes:
        if not isinstance(node, dict) or not isinstance(node.get("id"), str):
            raise GateFailure("cargo metadata contains a malformed dependency node")
        if node["id"] in node_by_id:
            raise GateFailure("cargo metadata contains a duplicate dependency node")
        node_by_id[node["id"]] = node

    def dependencies(name):
        node = node_by_id.get(package_ids[name])
        if node is None or not isinstance(node.get("deps"), list):
            raise GateFailure(f"cargo metadata omitted the {name} dependency node")
        result = []
        for dependency in node["deps"]:
            if not isinstance(dependency, dict):
                raise GateFailure(f"cargo metadata contains a malformed {name} dependency")
            alias = dependency.get("name")
            package_id = dependency.get("pkg")
            kinds = dependency.get("dep_kinds")
            if not isinstance(alias, str) or not isinstance(package_id, str) or not isinstance(kinds, list):
                raise GateFailure(f"cargo metadata contains a malformed {name} dependency")
            for kind in kinds:
                if not isinstance(kind, dict) or set(kind) != {"kind", "target"}:
                    raise GateFailure(f"cargo metadata contains malformed dependency kinds for {name}")
                result.append((alias, package_id, kind["kind"], kind["target"]))
        return result

    expected = {
        "wizrt": [],
        "wizrun": [("wizrt", package_ids["wizrt"], None, None)],
        "wizrt-target-witness": [
            ("wizc", package_ids["wizc"], "dev", None),
            ("wizrt", package_ids["wizrt"], None, None),
        ],
    }
    for name, required in expected.items():
        actual = sorted(dependencies(name), key=lambda item: tuple(str(part) for part in item))
        wanted = sorted(required, key=lambda item: tuple(str(part) for part in item))
        if actual != wanted:
            raise GateFailure(f"cargo metadata resolved an unexpected {name} dependency graph")
    return {
        "production_closure": {
            "wizrt": [],
            "wizrun": ["wizrt"],
            "wizrt-target-witness": ["wizrt"],
        },
        "target_witness_dev_dependencies": ["wizc"],
    }


def verify_runtime_seam(source_root, cargo_metadata=None):
    source_root = Path(source_root)
    library = source_root / "crates" / "wizrt" / "src" / "lib.rs"
    manifest = source_root / "crates" / "wizrt" / "Cargo.toml"
    runner_root = source_root / "crates" / "wizrun"
    runner_manifest = runner_root / "Cargo.toml"
    runner_binary = runner_root / "src" / "main.rs"
    witness_root = source_root / "crates" / "wizrt-target-witness"
    witness_library = witness_root / "src" / "lib.rs"
    witness_manifest = witness_root / "Cargo.toml"
    witness_fixture = witness_root / "tests" / "fixture.rs"
    for path in (
        library,
        manifest,
        runner_manifest,
        runner_binary,
        witness_library,
        witness_manifest,
        witness_fixture,
    ):
        if not path.is_file() or _is_link(path):
            raise GateFailure(f"runtime seam file is missing or linked: {path.relative_to(source_root)}")

    library_source = library.read_text(encoding="utf-8")
    library_code = _rust_without_comments(library_source)
    if re.search(r"^#!\[no_std\]\s*$", library_code, re.MULTILINE) is None:
        raise GateFailure("wizrt is not declared no_std")
    if re.search(r"^extern crate alloc;\s*$", library_code, re.MULTILINE) is None:
        raise GateFailure("wizrt does not declare its alloc seam")
    forbid = re.search(r"^#!\[forbid\(unsafe_code\)\]\s*$", library_code, re.MULTILINE)
    if forbid is None or not _top_level(library_code, forbid.start()):
        raise GateFailure("wizrt does not forbid unsafe code at the crate root")
    tokens = _runtime_tokens(library_source, library_code)
    _verify_host_budget(source_root)

    runtime_manifest = tomllib.loads(manifest.read_text(encoding="utf-8"))
    runtime_package = runtime_manifest.get("package")
    if not isinstance(runtime_package, dict) or runtime_package.get("name") != "wizrt":
        raise GateFailure("runtime manifest does not identify wizrt")
    _reject_manifest_target_controls(runtime_manifest, runtime_package, "wizrt")
    for location, dependencies in _dependency_tables(runtime_manifest):
        if dependencies:
            raise GateFailure(f"wizrt {location} must remain empty at the scalar handoff")
    runtime_build = source_root / "crates" / "wizrt" / "build.rs"
    if runtime_build.exists() or _is_link(runtime_build):
        raise GateFailure("wizrt must not have a host build script")

    forbidden = re.compile(r"\bstd::|\bextern\s+crate\s+std\b|\b(?:wizc|wzi|wizrun)::")
    runtime_sources = sorted((source_root / "crates" / "wizrt" / "src").rglob("*.rs"))
    if not runtime_sources:
        raise GateFailure("wizrt has no runtime sources")
    for path in runtime_sources:
        source = path.read_text(encoding="utf-8")
        code = _rust_without_comments(source)
        if _is_link(path) or forbidden.search(code):
            raise GateFailure(
                f"wizrt source crosses the compiler or std boundary: {path.relative_to(source_root)}"
            )
        if re.search(r"\bunsafe\b", code):
            raise GateFailure(f"wizrt source contains unsafe code: {path.relative_to(source_root)}")
        if re.search(r"#\s*\[\s*path\b|\binclude\s*!", code):
            raise GateFailure(
                f"wizrt source redirects module sources: {path.relative_to(source_root)}"
            )

    driver = source_root / "crates" / "wizrt" / "src" / "driver.rs"
    if not driver.is_file() or _is_link(driver):
        raise GateFailure("wizrt does not declare TargetDriver in driver.rs")
    _verify_target_driver_contract(
        _rust_without_comments(driver.read_text(encoding="utf-8")), library_code
    )

    runner = tomllib.loads(runner_manifest.read_text(encoding="utf-8"))
    runner_package = runner.get("package")
    if not isinstance(runner_package, dict) or runner_package.get("name") != "wizrun":
        raise GateFailure("runner manifest does not identify wizrun")
    _reject_manifest_target_controls(runner, runner_package, "wizrun")
    runner_build = runner_root / "build.rs"
    if runner_build.exists() or _is_link(runner_build):
        raise GateFailure("wizrun must not have a host build script")
    dependencies = runner.get("dependencies", {})
    if not isinstance(dependencies, dict) or set(dependencies) != {"wizrt"}:
        raise GateFailure("wizrun must have exactly one runtime dependency: wizrt")
    _resolved_manifest_dependency(
        source_root,
        runner_manifest,
        runner,
        "dependencies",
        "wizrt",
        "wizrt",
        "crates/wizrt",
    )
    for location, table in _dependency_tables(runner):
        if location != "dependencies" and table:
            raise GateFailure(f"wizrun has an unexpected production dependency table: {location}")

    witness = tomllib.loads(witness_manifest.read_text(encoding="utf-8"))
    witness_package = witness.get("package")
    if (
        not isinstance(witness_package, dict)
        or witness_package.get("name") != "wizrt-target-witness"
    ):
        raise GateFailure("target-witness manifest does not identify wizrt-target-witness")
    _reject_manifest_target_controls(witness, witness_package, "target witness")
    witness_dependencies = witness.get("dependencies", {})
    if not isinstance(witness_dependencies, dict) or set(witness_dependencies) != {"wizrt"}:
        raise GateFailure("target witness must have exactly one production dependency: wizrt")
    _resolved_manifest_dependency(
        source_root,
        witness_manifest,
        witness,
        "dependencies",
        "wizrt",
        "wizrt",
        "crates/wizrt",
    )
    for location, table in _dependency_tables(witness):
        if location != "dependencies" and table:
            raise GateFailure(
                f"target witness has an unexpected production dependency table: {location}"
            )
    witness_dev_dependencies = witness.get("dev-dependencies", {})
    if (
        not isinstance(witness_dev_dependencies, dict)
        or set(witness_dev_dependencies) != {"wizc"}
    ):
        raise GateFailure("target witness must use wizc only as its fixture dev-dependency")
    _resolved_manifest_dependency(
        source_root,
        witness_manifest,
        witness,
        "dev-dependencies",
        "wizc",
        "wizc",
        "crates/wizc",
    )
    witness_build = witness_root / "build.rs"
    if witness_build.exists() or _is_link(witness_build):
        raise GateFailure("target witness must not have a host build script")
    witness_source = witness_library.read_text(encoding="utf-8")
    witness_code = _rust_without_comments(witness_source)
    if re.search(r"^#!\[no_std\]\s*$", witness_code, re.MULTILINE) is None:
        raise GateFailure("target witness is not declared no_std")
    if re.search(r"^extern crate alloc;\s*$", witness_code, re.MULTILINE) is None:
        raise GateFailure("target witness does not declare its alloc seam")
    if forbidden.search(witness_code):
        raise GateFailure("target-witness production source crosses the compiler or std boundary")
    witness_test_source = witness_fixture.read_text(encoding="utf-8")
    _verify_witness_fixture(witness_test_source)
    shared_fixture = (source_root / FIXTURE).resolve()
    if not shared_fixture.is_file() or _is_link(shared_fixture):
        raise GateFailure("target-witness shared fixture is missing or linked")

    source_hashes = {
        path.relative_to(source_root).as_posix(): sha256_file(path)
        for path in runtime_sources
    }
    encoded = json.dumps(source_hashes, sort_keys=True, separators=(",", ":")).encode("ascii")
    result = {
        "alloc_declared": True,
        "compiler_independent": True,
        "manifest_sha256": sha256_file(manifest),
        "no_std_declared": True,
        "runner_dependency": "wizrt",
        "runner_manifest_sha256": sha256_file(runner_manifest),
        "source_manifest_sha256": sha256_bytes(encoded),
        "target": TARGET_TRIPLE,
        "target_witness": {
            "dev_dependencies": ["wizc"],
            "manifest_sha256": sha256_file(witness_manifest),
            "production_dependencies": ["wizrt"],
            "shared_fixture": FIXTURE,
            "shared_fixture_sha256": sha256_file(shared_fixture),
            "source_sha256": sha256_file(witness_library),
            "test_name": WITNESS_TEST_NAME,
            "test_sha256": sha256_file(witness_fixture),
        },
        "tokens": tokens,
    }
    if cargo_metadata is not None:
        result["resolved_dependency_graph"] = _cargo_dependency_graph(
            source_root, cargo_metadata
        )
    return result


def _witness_test_result(output):
    try:
        lines = output.decode("utf-8", errors="strict").splitlines()
    except UnicodeDecodeError as error:
        raise GateFailure("target-witness test output is not UTF-8") from error
    test_lines = [
        line
        for line in lines
        if line.startswith("test ") and not line.startswith("test result:")
    ]
    expected_test = f"test {WITNESS_TEST_NAME} ... ok"
    summary = re.compile(
        r"test result: ok\. 1 passed; 0 failed; 0 ignored; 0 measured; "
        r"0 filtered out; finished in [0-9.]+s"
    )
    summaries = [line for line in lines if line.startswith("test result:")]
    if lines.count("running 1 test") != 1 or test_lines != [expected_test]:
        raise GateFailure("target-witness command did not execute exactly its named test")
    if len(summaries) != 1 or summary.fullmatch(summaries[0]) is None:
        raise GateFailure("target-witness command did not report exactly one passing test")
    return {"name": WITNESS_TEST_NAME, "passed": 1}


def inspect_artifact(path):
    path = Path(path)
    metadata = path.lstat()
    if not stat.S_ISREG(metadata.st_mode) or _is_link(path):
        raise GateFailure("compiler output is not a regular artifact")
    data = path.read_bytes()
    if len(data) < 16:
        raise GateFailure("compiler output is shorter than the versioned header")
    if data[:8] != ARTIFACT_MAGIC:
        raise GateFailure("compiler output has the wrong artifact magic")
    major, minor, declared_length = struct.unpack_from("<HHI", data, 8)
    if (major, minor) != (ARTIFACT_MAJOR, ARTIFACT_MINOR):
        raise GateFailure(f"compiler output has unsupported artifact version {major}.{minor}")
    if declared_length != len(data):
        raise GateFailure("compiler output length does not match its header")
    return {
        "bytes": len(data),
        "format": ARTIFACT_ABI,
        "header_magic_hex": data[:8].hex(),
        "major": major,
        "minor": minor,
        "sha256": sha256_bytes(data),
    }


def _host_binary(target_dir, name):
    release = Path(target_dir) / "release"
    suffixes = (".exe", ".cmd") if os.name == "nt" else ("",)
    for suffix in suffixes:
        candidate = release / f"{name}{suffix}"
        if candidate.is_file() and not _is_link(candidate):
            if os.name == "nt" or os.access(candidate, os.X_OK):
                return candidate.resolve()
    raise GateFailure(f"cargo did not produce the {name} host executable")


def _source_identity(root):
    root = Path(root)
    toolchain = root / "rust-toolchain.toml"
    lock = root / "Cargo.lock"
    fixture = root / FIXTURE
    for path in (toolchain, lock, fixture):
        if not path.is_file() or _is_link(path):
            raise GateFailure(f"pinned source is missing a regular {path.relative_to(root)}")
    toolchain_document = tomllib.loads(toolchain.read_text(encoding="utf-8"))
    unexpected_top_level = set(toolchain_document) - {"toolchain"}
    if unexpected_top_level:
        raise GateFailure(
            "rust-toolchain.toml contains unsupported top-level field "
            f"{min(unexpected_top_level)}"
        )
    toolchain_configuration = toolchain_document.get("toolchain")
    if not isinstance(toolchain_configuration, dict):
        raise GateFailure("rust-toolchain.toml must contain one toolchain table")
    unexpected = set(toolchain_configuration) - {
        "channel",
        "components",
        "profile",
        "targets",
    }
    if unexpected:
        raise GateFailure(
            f"rust-toolchain.toml contains unsupported toolchain field {min(unexpected)}"
        )
    channel = toolchain_configuration.get("channel")
    if not isinstance(channel, str) or not re.fullmatch(r"\d+\.\d+\.\d+", channel):
        raise GateFailure("rust-toolchain.toml must pin one exact released toolchain")
    profile = toolchain_configuration.get("profile")
    if profile not in {"minimal", "default", "complete"}:
        raise GateFailure("rust-toolchain.toml must pin one rustup profile")

    def string_list(name):
        values = toolchain_configuration.get(name, [])
        if (
            not isinstance(values, list)
            or any(
                not isinstance(value, str)
                or re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]*", value) is None
                for value in values
            )
            or len(values) != len(set(values))
        ):
            raise GateFailure(
                f"rust-toolchain.toml must contain unique single-name {name}"
            )
        return values

    components = string_list("components")
    targets = string_list("targets")
    if TARGET_TRIPLE not in targets:
        raise GateFailure(f"rust-toolchain.toml must install the {TARGET_TRIPLE} target")
    return {
        "cargo_lock_sha256": sha256_file(lock),
        "fixture_sha256": sha256_file(fixture),
        "rust_toolchain": channel,
        "rust_toolchain_components": components,
        "rust_toolchain_profile": profile,
        "rust_toolchain_sha256": sha256_file(toolchain),
        "rust_toolchain_targets": targets,
    }


def run_handoff_gate(
    root,
    output,
    revision,
    remote,
    ref,
    *,
    git="git",
    rustup="rustup",
    environment=None,
    fetch_timeout_seconds=DEFAULT_FETCH_TIMEOUT_SECONDS,
    build_timeout_seconds=DEFAULT_COMMAND_TIMEOUT_SECONDS,
    run_timeout_seconds=DEFAULT_RUN_TIMEOUT_SECONDS,
    log_limit_bytes=DEFAULT_LOG_LIMIT_BYTES,
):
    root = Path(root).resolve()
    output = validate_output(root, output)
    revision = validate_revision(revision)
    remote = validate_remote(remote)
    ref = validate_ref(ref)
    git = _tool_prefix(git)
    rustup = _tool_prefix(rustup)
    environment = dict(os.environ if environment is None else environment)
    checkout_environment = controlled_environment(environment)
    reset_directory(output)
    logs = output / "logs"
    logs.mkdir()
    report = {
        "schema_version": SCHEMA_VERSION,
        "status": "fail",
        "failure": None,
        "configuration": {
            "artifact_abi": ARTIFACT_ABI,
            "checkout_environment": _public_environment(checkout_environment),
            "fixture": FIXTURE,
            "log_limit_bytes": log_limit_bytes,
            "ref": ref,
            "remote": remote,
            "requested_revision": revision,
            "runtime_abi": RUNTIME_ABI,
            "target": TARGET_TRIPLE,
        },
        "platform": {
            "machine": platform.machine(),
            "system": platform.system(),
        },
        "python": platform.python_version(),
        "provenance": {},
        "runs": [],
        "builds": [],
    }

    def execute(label, argv, cwd, run_environment, timeout, *, require_success=True):
        stdout_path = logs / f"{label}.stdout.log"
        stderr_path = logs / f"{label}.stderr.log"
        run = run_controlled(
            argv,
            cwd,
            run_environment,
            stdout_path,
            stderr_path,
            timeout,
            log_limit_bytes=log_limit_bytes,
        )
        run["label"] = label
        run["stdout"]["path"] = stdout_path.relative_to(output).as_posix()
        run["stderr"]["path"] = stderr_path.relative_to(output).as_posix()
        report["runs"].append(run)
        stderr = stderr_path.read_bytes()
        if require_success:
            _require_success(run, label, stderr)
        return run, stdout_path.read_bytes(), stderr

    try:
        check_ref, _, _ = execute(
            "git-check-ref",
            git + ["check-ref-format", ref],
            root,
            checkout_environment,
            fetch_timeout_seconds,
        )
        del check_ref
        _, advertised, _ = execute(
            "git-ls-remote",
            git + ["ls-remote", "--exit-code", remote, ref, f"{ref}^{{}}"],
            root,
            checkout_environment,
            fetch_timeout_seconds,
        )
        resolution = _parse_remote_resolution(advertised, ref, revision)
        report["provenance"]["remote"] = resolution

        checkouts = []
        for name in ("a", "b"):
            source = output / "sources" / name
            source.mkdir(parents=True)
            execute(
                f"checkout-{name}-init",
                git + ["init", "--quiet", str(source)],
                root,
                checkout_environment,
                fetch_timeout_seconds,
            )
            execute(
                f"checkout-{name}-longpaths",
                git + ["-C", str(source), "config", "core.longpaths", "true"],
                root,
                checkout_environment,
                fetch_timeout_seconds,
            )
            execute(
                f"checkout-{name}-autocrlf",
                git + ["-C", str(source), "config", "core.autocrlf", "false"],
                root,
                checkout_environment,
                fetch_timeout_seconds,
            )
            execute(
                f"checkout-{name}-eol",
                git + ["-C", str(source), "config", "core.eol", "lf"],
                root,
                checkout_environment,
                fetch_timeout_seconds,
            )
            execute(
                f"checkout-{name}-fetch",
                git
                + [
                    "-C",
                    str(source),
                    "fetch",
                    "--quiet",
                    "--no-tags",
                    "--depth=1",
                    remote,
                    ref,
                ],
                root,
                checkout_environment,
                fetch_timeout_seconds,
            )
            _, fetched, _ = execute(
                f"checkout-{name}-fetched-revision",
                git + ["-C", str(source), "rev-parse", "FETCH_HEAD^{commit}"],
                root,
                checkout_environment,
                fetch_timeout_seconds,
            )
            if fetched.decode("ascii").strip() != revision:
                raise GateFailure(f"checkout {name} fetched a revision different from the advertised pin")
            execute(
                f"checkout-{name}-detach",
                git + ["-C", str(source), "checkout", "--quiet", "--detach", revision],
                root,
                checkout_environment,
                fetch_timeout_seconds,
            )
            _, tree, _ = execute(
                f"checkout-{name}-tree",
                git + ["-C", str(source), "rev-parse", "HEAD^{tree}"],
                root,
                checkout_environment,
                fetch_timeout_seconds,
            )
            checkouts.append(
                {
                    "name": name,
                    "source": source,
                    "tree": tree.decode("ascii").strip(),
                }
            )

        identities = [_source_identity(checkout["source"]) for checkout in checkouts]
        if identities[0] != identities[1]:
            raise GateFailure("the two fetched source identities differ")
        static_seams = [verify_runtime_seam(checkout["source"]) for checkout in checkouts]
        if static_seams[0] != static_seams[1]:
            raise GateFailure("the two fetched runtime seams differ")
        if checkouts[0]["tree"] != checkouts[1]["tree"]:
            raise GateFailure("the two fetched Git trees differ")
        report["provenance"].update(
            {
                "cargo_lock_sha256": identities[0]["cargo_lock_sha256"],
                "fixture_sha256": identities[0]["fixture_sha256"],
                "git_tree": checkouts[0]["tree"],
                "rust_toolchain": identities[0]["rust_toolchain"],
                "rust_toolchain_components": identities[0]["rust_toolchain_components"],
                "rust_toolchain_profile": identities[0]["rust_toolchain_profile"],
                "rust_toolchain_sha256": identities[0]["rust_toolchain_sha256"],
                "rust_toolchain_targets": identities[0]["rust_toolchain_targets"],
            }
        )

        _, commit_epoch_bytes, _ = execute(
            "git-commit-epoch",
            git + ["-C", str(checkouts[0]["source"]), "show", "-s", "--format=%ct", revision],
            root,
            checkout_environment,
            fetch_timeout_seconds,
        )
        commit_epoch_text = commit_epoch_bytes.decode("ascii").strip()
        if not commit_epoch_text.isdigit():
            raise GateFailure("pinned commit has no canonical integer timestamp")
        commit_epoch = int(commit_epoch_text)
        report["provenance"]["source_date_epoch"] = commit_epoch

        cargo_home = output / "cargo-home"
        cargo_home.mkdir()
        if any(cargo_home.iterdir()):
            raise GateFailure("evidence-local Cargo home was not created empty")
        rustup_home = output / "rustup-home"
        rustup_home.mkdir()
        if any(rustup_home.iterdir()):
            raise GateFailure("evidence-local Rustup home was not created empty")
        tool_environment = controlled_environment(
            environment,
            source_date_epoch=commit_epoch,
            cargo_home=cargo_home,
            rustup_home=rustup_home,
        )
        tool_versions = {}
        report["provenance"]["tools"] = tool_versions
        _, git_version, _ = execute(
            "tool-git",
            git + ["--version"],
            checkouts[0]["source"],
            checkout_environment,
            fetch_timeout_seconds,
        )
        git_version_text = git_version.decode("utf-8", errors="strict").strip()
        if not git_version_text:
            raise GateFailure("git returned an empty version identity")
        tool_versions["git"] = {"output": git_version_text}

        install_command = rustup + [
            "toolchain",
            "install",
            identities[0]["rust_toolchain"],
            "--profile",
            identities[0]["rust_toolchain_profile"],
        ]
        if identities[0]["rust_toolchain_components"]:
            install_command.extend(
                ["--component", ",".join(identities[0]["rust_toolchain_components"])]
            )
        if identities[0]["rust_toolchain_targets"]:
            install_command.extend(
                ["--target", ",".join(identities[0]["rust_toolchain_targets"])]
            )
        install_command.append("--no-self-update")
        toolchain_acquisition = {
            "command": install_command,
            "completed": False,
            "components": identities[0]["rust_toolchain_components"],
            "environment": _public_environment(tool_environment),
            "fresh_rustup_home": True,
            "profile": identities[0]["rust_toolchain_profile"],
            "rustup_home": rustup_home.relative_to(output).as_posix(),
            "targets": identities[0]["rust_toolchain_targets"],
            "toolchain": identities[0]["rust_toolchain"],
        }
        report["provenance"]["toolchain_acquisition"] = toolchain_acquisition
        execute(
            "rustup-toolchain-install",
            install_command,
            checkouts[0]["source"],
            tool_environment,
            build_timeout_seconds,
        )
        toolchain_acquisition["completed"] = True

        _, rustup_version, _ = execute(
            "tool-rustup",
            rustup + ["--version"],
            checkouts[0]["source"],
            tool_environment,
            fetch_timeout_seconds,
        )
        rustup_version_text = rustup_version.decode("utf-8", errors="strict").strip()
        if not rustup_version_text:
            raise GateFailure("rustup returned an empty version identity")
        tool_versions["rustup"] = {"output": rustup_version_text}

        cargo = rustup + ["run", identities[0]["rust_toolchain"], "cargo"]
        rustc = rustup + ["run", identities[0]["rust_toolchain"], "rustc"]
        for label, command in (
            ("cargo", cargo + ["--version", "--verbose"]),
            ("rustc", rustc + ["--version", "--verbose"]),
        ):
            _, version, _ = execute(
                f"tool-{label}",
                command,
                checkouts[0]["source"],
                tool_environment,
                fetch_timeout_seconds,
            )
            text = version.decode("utf-8", errors="strict").strip()
            if not text:
                raise GateFailure(f"{label} returned an empty version identity")
            release = _tool_release(text, label)
            tool_versions[label] = {"output": text, "release": release}
            if release != identities[0]["rust_toolchain"]:
                raise GateFailure(
                    f"{label} release {release} does not match pinned toolchain "
                    f"{identities[0]['rust_toolchain']}"
                )
        if any(cargo_home.iterdir()):
            raise GateFailure("tool identity checks populated the fresh Cargo home")
        fetch_command = cargo + ["fetch", "--locked"]
        dependency_fetch = {
            "cargo_home": cargo_home.relative_to(output).as_posix(),
            "command": fetch_command,
            "completed": False,
            "environment": _public_environment(tool_environment),
            "fresh_cargo_home": True,
        }
        report["provenance"]["dependency_fetch"] = dependency_fetch
        execute(
            "cargo-fetch-locked",
            fetch_command,
            checkouts[0]["source"],
            tool_environment,
            fetch_timeout_seconds,
        )
        dependency_fetch["completed"] = True

        metadata_environment = controlled_environment(
            environment,
            source_date_epoch=commit_epoch,
            cargo_home=cargo_home,
            cargo_offline=True,
            rustup_home=rustup_home,
        )
        metadata_documents = []
        for checkout in checkouts:
            _, metadata_bytes, _ = execute(
                f"cargo-metadata-{checkout['name']}",
                cargo
                + [
                    "metadata",
                    "--format-version",
                    "1",
                    "--locked",
                    "--offline",
                ],
                checkout["source"],
                metadata_environment,
                fetch_timeout_seconds,
            )
            metadata_documents.append(
                _strict_json(metadata_bytes, f"checkout {checkout['name']} cargo metadata")
            )
        seams = [
            verify_runtime_seam(checkout["source"], metadata)
            for checkout, metadata in zip(checkouts, metadata_documents)
        ]
        if seams[0] != seams[1]:
            raise GateFailure("the two resolved runtime seams differ")
        for static, resolved in zip(static_seams, seams):
            if {
                key: value
                for key, value in resolved.items()
                if key != "resolved_dependency_graph"
            } != static:
                raise GateFailure("runtime seam changed during dependency resolution")
        report["provenance"]["runtime_seam"] = seams[0]

        def verify_clean(checkout, suffix):
            _, head, _ = execute(
                f"clean-{checkout['name']}-{suffix}-head",
                git + ["-C", str(checkout["source"]), "rev-parse", "HEAD^{commit}"],
                root,
                checkout_environment,
                fetch_timeout_seconds,
            )
            if head.decode("ascii").strip() != revision:
                raise GateFailure(f"checkout {checkout['name']} moved away from the pinned revision")
            _, status_output, _ = execute(
                f"clean-{checkout['name']}-{suffix}-status",
                git
                + [
                    "-C",
                    str(checkout["source"]),
                    "status",
                    "--porcelain=v1",
                    "--untracked-files=all",
                    "-z",
                ],
                root,
                checkout_environment,
                fetch_timeout_seconds,
            )
            if status_output:
                raise GateFailure(f"checkout {checkout['name']} changed during the handoff gate")

        artifact_paths = []
        for checkout in checkouts:
            verify_clean(checkout, "before")
            name = checkout["name"]
            target_dir = output / "builds" / name / "target"
            artifact = output / "builds" / name / "scalar-contract.wzb"
            artifact.parent.mkdir(parents=True, exist_ok=True)
            build_environment = controlled_environment(
                environment,
                cargo_target_dir=target_dir,
                source_date_epoch=commit_epoch,
                cargo_home=cargo_home,
                cargo_offline=True,
                rustup_home=rustup_home,
            )
            host_command = cargo + ["build", "--release", "--locked", "-p", "wzi", "-p", "wizrun"]
            execute(
                f"build-{name}-host",
                host_command,
                checkout["source"],
                build_environment,
                build_timeout_seconds,
            )
            verify_clean(checkout, "after-host-build")
            witness_test_command = cargo + [
                "test",
                "-p",
                "wizrt-target-witness",
                "--test",
                "fixture",
                "--locked",
                "--",
                "--exact",
                WITNESS_TEST_NAME,
            ]
            _, witness_test_output, _ = execute(
                f"build-{name}-target-witness-test",
                witness_test_command,
                checkout["source"],
                build_environment,
                build_timeout_seconds,
            )
            witness_test_result = _witness_test_result(witness_test_output)
            verify_clean(checkout, "after-target-witness-test")
            target_command = cargo + [
                "build",
                "--release",
                "--locked",
                "-p",
                "wizrt",
                "-p",
                "wizrt-target-witness",
                "--target",
                TARGET_TRIPLE,
            ]
            execute(
                f"build-{name}-target-runtime",
                target_command,
                checkout["source"],
                build_environment,
                build_timeout_seconds,
            )
            verify_clean(checkout, "after-target-build")
            wzi = _host_binary(target_dir, "wzi")
            wizrun = _host_binary(target_dir, "wizrun")
            compiler_command = [
                str(wzi),
                "build",
                str(checkout["source"] / FIXTURE),
                "--output",
                str(artifact),
            ]
            execute(
                f"artifact-{name}-build",
                compiler_command,
                checkout["source"],
                build_environment,
                run_timeout_seconds,
            )
            artifact_record = inspect_artifact(artifact)
            artifact_record["path"] = artifact.relative_to(output).as_posix()
            artifact_paths.append(artifact)
            _, runtime_output, runtime_error = execute(
                f"artifact-{name}-run",
                [str(wizrun), str(artifact)],
                checkout["source"],
                build_environment,
                run_timeout_seconds,
            )
            if runtime_output != EXPECTED_OUTPUT or runtime_error:
                raise GateFailure(f"detached runtime output differs for build {name}")
            unsupported = artifact.with_name("unsupported-version.wzb")
            unsupported_bytes = bytearray(artifact.read_bytes())
            unsupported_major = ARTIFACT_MAJOR + 1
            struct.pack_into("<H", unsupported_bytes, 8, unsupported_major)
            _atomic_bytes(unsupported, unsupported_bytes)
            rejection_label = f"artifact-{name}-reject-version"
            rejection, rejection_output, rejection_error = execute(
                rejection_label,
                [str(wizrun), str(unsupported)],
                checkout["source"],
                build_environment,
                run_timeout_seconds,
                require_success=False,
            )
            _require_completed(rejection, rejection_label)
            expected_rejection = b"error: artifact version is unsupported\n"
            if rejection["exit_code"] != 1:
                raise GateFailure(
                    f"detached runtime accepted unsupported artifact version "
                    f"{unsupported_major}.{ARTIFACT_MINOR} for build {name}"
                )
            if rejection_output or rejection_error != expected_rejection:
                raise GateFailure(
                    f"detached runtime returned the wrong unsupported-version outcome "
                    f"for build {name}"
                )
            verify_clean(checkout, "after-fixture")
            report["builds"].append(
                {
                    "artifact": artifact_record,
                    "commands": {
                        "artifact": compiler_command,
                        "host": host_command,
                        "reject_version": [str(wizrun), str(unsupported)],
                        "run": [str(wizrun), str(artifact)],
                        "target_runtime": target_command,
                        "target_witness_test": witness_test_command,
                    },
                    "environment": _public_environment(build_environment),
                    "name": name,
                    "output": {
                        "bytes": len(runtime_output),
                        "sha256": sha256_bytes(runtime_output),
                    },
                    "revision": revision,
                    "source": checkout["source"].relative_to(output).as_posix(),
                    "source_clean": True,
                    "tree": checkout["tree"],
                    "version_rejection": {
                        "artifact": unsupported.relative_to(output).as_posix(),
                        "exit_code": rejection["exit_code"],
                        "major": unsupported_major,
                        "minor": ARTIFACT_MINOR,
                        "sha256": sha256_bytes(unsupported_bytes),
                        "stderr_sha256": sha256_bytes(rejection_error),
                    },
                    "witness_test": witness_test_result,
                    "wzi_sha256": sha256_file(wzi),
                    "wizrun_sha256": sha256_file(wizrun),
                }
            )

        first, second = report["builds"]
        if artifact_paths[0].read_bytes() != artifact_paths[1].read_bytes():
            raise GateFailure("the two clean builds emitted different artifact bytes")
        if first["artifact"]["bytes"] != second["artifact"]["bytes"]:
            raise GateFailure("the two clean builds emitted different artifact lengths")
        if first["output"] != second["output"]:
            raise GateFailure("the two detached runtime executions differed")
        first_rejection = dict(first["version_rejection"])
        second_rejection = dict(second["version_rejection"])
        del first_rejection["artifact"]
        del second_rejection["artifact"]
        if first_rejection != second_rejection:
            raise GateFailure("the two detached runtime version rejections differed")
        report["comparison"] = {
            "artifact_bytes_identical": True,
            "artifact_sha256": first["artifact"]["sha256"],
            "detached_output_identical": True,
            "detached_output_sha256": first["output"]["sha256"],
            "expected_output_sha256": sha256_bytes(EXPECTED_OUTPUT),
            "independent_source_trees": True,
            "unsupported_version_rejected": True,
        }
        report["status"] = "pass"
    except (GateFailure, UnicodeError, OSError, tomllib.TOMLDecodeError) as error:
        report["failure"] = f"{type(error).__name__}: {error}"
    finally:
        write_report(output, report)
    return report


def parse_args(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--revision", required=True, help="full lowercase pinned Git object ID")
    parser.add_argument("--remote", required=True, help="reachable Git remote URL or path")
    parser.add_argument("--ref", required=True, help="fully qualified refs/heads/* or refs/tags/*")
    parser.add_argument("--repo", type=Path, default=Path.cwd(), help="wizards-ink repository root")
    parser.add_argument(
        "--output",
        type=Path,
        default=Path("target/os-handoff-gate"),
        help="evidence directory below the repository target directory",
    )
    parser.add_argument("--git", default="git", help="Git executable")
    parser.add_argument("--rustup", default="rustup", help="Rustup bootstrap executable")
    parser.add_argument("--fetch-timeout", type=float, default=DEFAULT_FETCH_TIMEOUT_SECONDS)
    parser.add_argument("--build-timeout", type=float, default=DEFAULT_COMMAND_TIMEOUT_SECONDS)
    parser.add_argument("--run-timeout", type=float, default=DEFAULT_RUN_TIMEOUT_SECONDS)
    return parser.parse_args(argv)


def main(argv=None):
    arguments = parse_args(argv)
    root = arguments.repo.resolve()
    output = arguments.output
    if not output.is_absolute():
        output = root / output
    try:
        report = run_handoff_gate(
            root,
            output,
            arguments.revision,
            arguments.remote,
            arguments.ref,
            git=arguments.git,
            rustup=arguments.rustup,
            fetch_timeout_seconds=arguments.fetch_timeout,
            build_timeout_seconds=arguments.build_timeout,
            run_timeout_seconds=arguments.run_timeout,
        )
    except ValueError as error:
        print(f"error: {error}", file=sys.stderr)
        return 2
    if report["status"] != "pass":
        print(f"handoff gate failed: {report['failure']}", file=sys.stderr)
        return 1
    print(json.dumps(report["comparison"], sort_keys=True))
    return 0


if __name__ == "__main__":
    if len(sys.argv) > 1 and sys.argv[1] == WINDOWS_BOOTSTRAP:
        raise SystemExit(_windows_bootstrap(sys.argv[2:]))
    raise SystemExit(main())
