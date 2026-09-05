import datetime
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import time


CHECKOUT = Path(__file__).resolve().parents[2]
EVIDENCE = Path(__file__).resolve().parent
COMMIT = "4c6a2140964c5502f8a63ffa424dbc64fd76a3cd"


def capture(args):
    result = subprocess.run(args, cwd=CHECKOUT, capture_output=True, text=True, encoding="utf-8", errors="replace")
    return {"command": args, "exit_code": result.returncode, "stdout": result.stdout, "stderr": result.stderr}


def now():
    return datetime.datetime.now(datetime.timezone.utc).isoformat()


gate = sys.argv[1]
commands = {
    "wasm-clippy": ["cargo", "+1.97.1", "clippy", "-p", "wizc", "--target", "wasm32-unknown-unknown", "--locked", "--", "-D", "warnings"],
    "bare-runtime": ["cargo", "+1.97.1", "check", "-p", "wizrt", "--target", "x86_64-unknown-none", "--locked"],
    "msrv-default": ["cargo", "+1.95.0", "check", "--all-targets", "--locked"],
    "dependency-audit": ["cargo", "+1.97.1", "audit", "--deny", "warnings", "--db", str(EVIDENCE / "advisory-db"), "--format", "json"],
}
command = commands[gate]
head_before = capture(["git", "rev-parse", "HEAD"])
status_before = capture(["git", "status", "--porcelain"])
assert head_before["exit_code"] == 0 and head_before["stdout"].strip() == COMMIT, head_before
assert status_before["exit_code"] == 0 and not status_before["stdout"].strip(), status_before
lock_before = hashlib.sha256((CHECKOUT / "Cargo.lock").read_bytes()).hexdigest()
env = os.environ.copy()
env["CARGO_TARGET_DIR"] = str(EVIDENCE / ("cargo-" + gate))
env["CARGO_TERM_COLOR"] = "never"
started_at = now()
started = time.monotonic()
with (EVIDENCE / (gate + ".stdout.log")).open("wb") as stdout, (EVIDENCE / (gate + ".stderr.log")).open("wb") as stderr:
    result = subprocess.run(command, cwd=CHECKOUT, env=env, stdout=stdout, stderr=stderr)
record = {
    "gate": gate,
    "command": command,
    "working_directory": str(CHECKOUT),
    "cargo_target_dir": env["CARGO_TARGET_DIR"],
    "commit": COMMIT,
    "started_at_utc": started_at,
    "finished_at_utc": now(),
    "elapsed_seconds": time.monotonic() - started,
    "exit_code": result.returncode,
    "head_before": head_before,
    "status_before": status_before,
    "head_after": capture(["git", "rev-parse", "HEAD"]),
    "status_after": capture(["git", "status", "--porcelain"]),
    "cargo_lock_sha256_before": lock_before,
    "cargo_lock_sha256_after": hashlib.sha256((CHECKOUT / "Cargo.lock").read_bytes()).hexdigest(),
    "log_files": [gate + ".stdout.log", gate + ".stderr.log"],
    "scope": "Local Windows x86_64-pc-windows-gnu host gate; this does not replace Linux/macOS matrix execution.",
}
if gate == "dependency-audit":
    record["advisory_database_head"] = capture(["git", "-C", str(EVIDENCE / "advisory-db"), "rev-parse", "HEAD"])
    record["advisory_database_origin"] = capture(["git", "-C", str(EVIDENCE / "advisory-db"), "remote", "get-url", "origin"])
(EVIDENCE / (gate + ".json")).write_text(json.dumps(record, indent=2) + "\n", encoding="utf-8")
print(json.dumps({"gate": gate, "exit_code": result.returncode, "elapsed_seconds": record["elapsed_seconds"], "record": str(EVIDENCE / (gate + ".json"))}))
sys.exit(result.returncode)
