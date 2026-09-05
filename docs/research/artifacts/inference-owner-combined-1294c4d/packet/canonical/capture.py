import hashlib
import json
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path

root = Path.cwd()
evidence = Path(__file__).resolve().parent
label = sys.argv[1]


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def sources():
    paths = [path for path in (root / "crates").rglob("*") if path.is_file() and path.suffix in {".rs", ".wzi", ".toml"}]
    paths.extend([root / "Cargo.toml", root / "Cargo.lock"])
    return {path.relative_to(root).as_posix(): digest(path) for path in sorted(paths)}


before = sources()
module = root / "crates/wizc/src/check/mod.rs"
temporary = root / "crates/wizc/src/check/pattern_parity.rs"
original = module.read_bytes()
assert not temporary.exists()
record = {"head": subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip(), "sourceHashes": before, "inputsSha256": digest(evidence / "inputs.json"), "harnessSha256": digest(evidence / "harness.rs")}
environment = dict(os.environ, WIZZY_PATTERN_INPUTS=str(evidence / "inputs.json"), WIZZY_PATTERN_OUTPUT=str(evidence / (label + ".json")))
command = ["cargo", "test", "-p", "wizc", "--lib", "--locked", "check::pattern_parity::capture", "--", "--ignored", "--exact"]
started = time.monotonic()
try:
    shutil.copyfile(evidence / "harness.rs", temporary)
    module.write_bytes(original + b"\n#[cfg(test)]\nmod pattern_parity;\n")
    with (evidence / (label + ".log")).open("wb") as output:
        result = subprocess.run(command, env=environment, stdout=output, stderr=subprocess.STDOUT)
finally:
    module.write_bytes(original)
    temporary.unlink()
record.update({"argv": command, "exitCode": result.returncode, "seconds": time.monotonic() - started, "sourceStable": before == sources(), "logSha256": digest(evidence / (label + ".log"))})
assert record["sourceStable"]
if result.returncode == 0:
    payload = evidence / (label + ".json")
    record.update({"payloadSha256": digest(payload), "payloadBytes": payload.stat().st_size})
(evidence / (label + "-capture.json")).write_text(json.dumps(record, indent=2) + "\n", encoding="utf-8", newline="\n")
print(json.dumps({key: value for key, value in record.items() if key != "sourceHashes"}), flush=True)
if result.returncode:
    print((evidence / (label + ".log")).read_text(encoding="utf-8")[-8000:])
raise SystemExit(result.returncode)
