import posixpath
import re
import resource
import subprocess
import tempfile
from pathlib import Path


TIMEOUT_SECONDS = 120
MEMORY_BYTES = 4 << 30
OUTPUT_BYTES = 64 << 20
ROOT = "/attempt"
SYSTEM = ["--ro-bind", "/usr", "/usr", "--symlink", "usr/bin", "/bin", "--symlink", "usr/lib", "/lib",
          "--symlink", "usr/lib64", "/lib64", "--ro-bind", "/etc/ld.so.cache", "/etc/ld.so.cache",
          "--ro-bind-try", "/etc/alternatives", "/etc/alternatives",
          "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp"]
UNCOUNTED = ("/usr/lib", "/usr/lib64", "/usr/local/lib", "/lib", "/lib64", "/proc", "/sys", "/dev")
OPENS = {"open", "openat", "openat2"}
CHANGES = {"creat", "truncate", "unlink", "unlinkat", "rename", "renameat", "renameat2", "mkdir", "mkdirat", "rmdir",
           "link", "linkat", "symlink", "symlinkat", "mknod", "mknodat", "chmod", "fchmodat", "chown", "fchownat",
           "utimensat"}
LAUNCHES = {"execve", "execveat", "fork", "vfork", "clone", "clone3"}
NETWORK = {"socket", "connect"}
CALL = re.compile(r"(\d+) +(\w+)\((.*)")
QUOTED = r'"((?:[^"\\]|\\.)*)"'
PATH = re.compile(rf"(?:(?:AT_FDCWD|\d+)<([^>]*)>, )?{QUOTED}")
OPENED = re.compile(r" = \d+<(/[^>]*)>$")


def limit() -> None:
    resource.setrlimit(resource.RLIMIT_DATA, (MEMORY_BYTES, MEMORY_BYTES))
    resource.setrlimit(resource.RLIMIT_FSIZE, (OUTPUT_BYTES, OUTPUT_BYTES))


def execute(argv: list[str], attempt: Path, cwd: str, installations: list[Path], environment: dict[str, str],
            stdin: str = "", cache: Path | None = None, readonly: bool = False,
            record: Path | None = None) -> tuple[int | None, str, str]:
    command = ["bwrap", "--unshare-all", "--die-with-parent", *SYSTEM,
               "--ro-bind" if readonly else "--bind", str(attempt), ROOT, "--chdir", cwd]
    for path in installations:
        if path != Path("/usr"):
            command += ["--ro-bind", str(path), str(path)]
        if path.name == "node_modules":
            command += ["--symlink", str(path), "/node_modules"]
    if cache:
        command += ["--bind", str(cache), "/cache"]
    command.append("--clearenv")
    for name, value in ({"HOME": "/tmp", "LANG": "C.UTF-8", "PATH": "/usr/bin"} | environment).items():
        command += ["--setenv", name, value]
    command += ["--", *argv]
    if record:
        calls = ",".join(sorted(OPENS | CHANGES | LAUNCHES | NETWORK))
        command = ["strace", "-f", "-y", "-qq", "--signal=none", "-e", f"trace={calls}", "-o", str(record), *command]
    with tempfile.TemporaryFile() as out, tempfile.TemporaryFile() as err:
        try:
            code = subprocess.run(command, input=stdin.encode(), stdout=out, stderr=err, timeout=TIMEOUT_SECONDS,
                                  preexec_fn=limit if record else None).returncode
        except subprocess.TimeoutExpired:
            return None, "", f"timed out after {TIMEOUT_SECONDS}s"
        out.seek(0)
        err.seek(0)
        return code, out.read().decode(errors="replace"), err.read().decode(errors="replace")


def inside(path: str, directories: list[str] | tuple[str, ...]) -> bool:
    return any(path == directory or path.startswith(directory + "/") for directory in directories)


def reached(record: Path, installations: list[Path]) -> set[str]:
    calls = []
    for line in record.read_text(encoding="utf-8", errors="replace").splitlines():
        if match := CALL.match(line):
            calls.append((*match.groups(), OPENED.search(line)))
    # The first launch is bwrap and the second is the program; every process seen before that is bwrap's own.
    launches = [index for index, call in enumerate(calls) if call[1] == "execve"]
    if len(launches) < 2:
        raise RuntimeError(f"the sandbox did not start the program:\n{record.read_text(errors='replace')[-2000:]}")
    start = launches[1]
    own = {call[0] for call in calls[:start]} - {calls[start][0]}
    uncounted = [ROOT, *UNCOUNTED, *map(str, installations)]
    events = set()
    for process, name, rest, opened in calls[start + 1:]:
        if process in own:
            continue
        if name in ("execve", "execveat"):
            events.add("launch " + PATH.search(rest).group(2))
        elif name in LAUNCHES:
            if "CLONE_THREAD" not in rest:
                events.add("launch a child process")
        elif name == "socket":
            if not rest.startswith("AF_UNIX"):
                events.add("network " + rest.split(",")[0].rstrip(")"))
        elif name == "connect":
            if path := re.search(rf"sun_path=@?{QUOTED}", rest):
                events.add("network " + path.group(1))
        else:
            write = name in CHANGES or re.search(r"O_WRONLY|O_RDWR|O_CREAT", rest)
            paths = [posixpath.normpath(posixpath.join(directory or ROOT, path)) for directory, path in PATH.findall(rest)]
            if opened:
                paths.append(opened.group(1))
            events |= {f"{'write' if write else 'read'} {path}" for path in paths if not inside(path, uncounted)}
    return events
