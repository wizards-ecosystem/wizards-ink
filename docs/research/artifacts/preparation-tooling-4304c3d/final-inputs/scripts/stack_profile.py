"""Run ordinary compiler callers and retain sampled frame-address evidence."""

import argparse
import hashlib
import json
import os
import platform
from pathlib import Path
import subprocess
import sys


METRIC = "max_observed_frame_address_displacement_bytes"


def child_environment(environment):
    result = dict(environment)
    result.pop("RUST_MIN_STACK", None)
    return result


def hash_files(root, paths):
    files = {}
    for name in sorted(set(paths)):
        path = root / name
        files[name] = hashlib.sha256(path.read_bytes()).hexdigest() if path.is_file() else "missing"
    encoded = json.dumps(files, ensure_ascii=True, sort_keys=True, separators=(",", ":")).encode()
    return {"sha256": hashlib.sha256(encoded).hexdigest(), "files": files}


def stability(before, built, after, binary_before, binary_after):
    return "stable" if before == built == after and binary_before == binary_after else "stale"


def validate_report(document, package, profile):
    if document["schema_version"] != 1 or document["metric"] != METRIC:
        raise ValueError("unexpected measurement schema or metric")
    if document["rust_min_stack_present"]:
        raise ValueError("measurement inherited RUST_MIN_STACK")
    if document["cargo_profile"] != profile:
        raise ValueError("measurement profile differs from the requested profile")
    runs = document["runs"]
    if [run["thread_kind"] for run in runs] != ["executable_main", "default_spawned"]:
        raise ValueError("both ordinary caller kinds must be measured")
    expected = 5 if package == "wizc" else 15
    for run in runs:
        reports = run["reports"]
        if len(reports) != expected or len({report["label"] for report in reports}) != expected:
            raise ValueError("missing or duplicate acceptance cases")
        for report in reports:
            sites = report["sites"]
            for name in ["calibration.baseline", "calibration.nested", "check.infer", "syntax.parse", "fmt.build"]:
                if sites[name]["samples"] < 1:
                    raise ValueError(f"no observations for {name}")
            if not report["os"] or not report["arch"]:
                raise ValueError("measurement needs platform metadata")
            if report["debug_assertions"] != (profile == "dev"):
                raise ValueError("measurement code generation profile is inconsistent")
            maximum = max(site[METRIC] for site in sites.values())
            if report[METRIC] != maximum:
                raise ValueError("reported displacement is inconsistent with the observations")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, default=Path("target/stack-profile"))
    args = parser.parse_args()
    root = Path(__file__).resolve().parent.parent
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    environment = child_environment(os.environ)

    def text(command):
        return subprocess.check_output(command, cwd=root, env=environment, text=True).strip()

    environment["WIZZY_PROFILE_RUSTC"] = text(["rustc", "-vV"])
    environment["WIZZY_PROFILE_COMMIT"] = text(["git", "rev-parse", "HEAD"])

    def sources():
        paths = text([
            "git", "ls-files", "--cached", "--others", "--exclude-standard", "-z", "--",
            "Cargo.toml", "Cargo.lock", "rust-toolchain.toml", ".cargo", "crates",
            "scripts/stack_profile.py", "scripts/test_stack_profile.py",
        ]).split("\0")
        return hash_files(root, [path for path in paths if path])

    manifest = {
        "schema_version": 1,
        "metric": METRIC,
        "platform": platform.platform(),
        "python": platform.python_version(),
        "rustc": environment["WIZZY_PROFILE_RUSTC"],
        "commit": environment["WIZZY_PROFILE_COMMIT"],
        "working_tree_dirty": bool(text(["git", "status", "--porcelain"])),
        "rustflags": environment.get("RUSTFLAGS", ""),
        "cargo_encoded_rustflags": environment.get("CARGO_ENCODED_RUSTFLAGS", ""),
        "rust_min_stack_removed": "RUST_MIN_STACK" in os.environ,
        "commands": [],
        "artifacts": [],
        "source_scope": "Tracked and untracked nonignored compiler crates, workspace Cargo files, .cargo configuration, and the measurement harness. Dependency versions/checksums are recorded by Cargo.lock; rustc -vV records the toolchain.",
    }

    def save():
        (output / "execution.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")

    def run(command, cargo_json=False):
        log = output / f"command-{len(manifest['commands']) + 1:02}.log"
        print("+", " ".join(command), flush=True)
        lines = []
        with log.open("wb") as captured:
            process = subprocess.Popen(command, cwd=root, env=environment, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
            for raw in process.stdout:
                captured.write(raw)
                line = raw.decode("utf-8", errors="replace")
                lines.append(line)
                if cargo_json:
                    try:
                        message = json.loads(line)
                    except ValueError:
                        print(line, end="", flush=True)
                    else:
                        rendered = message.get("message", {}).get("rendered")
                        if rendered:
                            print(rendered, end="", flush=True)
                else:
                    print(line, end="", flush=True)
            process.wait()
        manifest["commands"].append({"argv": command, "exit_code": process.returncode, "log": log.name})
        save()
        if process.returncode:
            raise subprocess.CalledProcessError(process.returncode, command)
        return lines

    save()
    run(["cargo", "test", "-p", "wizc", "--features", "stack-profile", "--locked", "--lib", "stack_profile::tests"])
    run(["cargo", "test", "-p", "wizc", "--features", "stack-profile", "--locked", "--test", "ordinary_stack"])
    run(["cargo", "test", "-p", "wzi", "--features", "stack-profile", "--locked", "--example", "stack_profile", "protocols_answer_on_an_ordinary_spawned_thread"])
    for profile in ["dev", "release"]:
        for package in ["wizc", "wzi"]:
            artifact = output / f"{package}-{profile}.json"
            before = sources()
            (output / f"{package}-{profile}-sources.json").write_text(json.dumps(before, indent=2) + "\n", encoding="utf-8")
            command = ["cargo", "build", "-p", package, "--features", "stack-profile", "--locked", "--example", "stack_profile", "--message-format=json"]
            if profile == "release":
                command.append("--release")
            binaries = []
            for line in run(command, cargo_json=True):
                try:
                    message = json.loads(line)
                except ValueError:
                    continue
                if message.get("reason") == "compiler-artifact" and message.get("target", {}).get("name") == "stack_profile" and message.get("executable"):
                    binaries.append(Path(message["executable"]))
            if len(binaries) != 1:
                raise ValueError("Cargo must identify exactly one profiling executable")
            binary = binaries[0]
            binary_before = hashlib.sha256(binary.read_bytes()).hexdigest()
            built = sources()
            run([str(binary), str(artifact)])
            binary_after = hashlib.sha256(binary.read_bytes()).hexdigest()
            after = sources()
            document = json.loads(artifact.read_text(encoding="utf-8"))
            document["provenance"] = {
                "status": stability(before["sha256"], built["sha256"], after["sha256"], binary_before, binary_after),
                "source_manifest": f"{package}-{profile}-sources.json",
                "sources_before_build_sha256": before["sha256"],
                "sources_after_build_sha256": built["sha256"],
                "sources_after_execution_sha256": after["sha256"],
                "binary_path": str(binary),
                "binary_before_execution_sha256": binary_before,
                "binary_after_execution_sha256": binary_after,
                "working_tree_dirty": manifest["working_tree_dirty"],
            }
            artifact.write_text(json.dumps(document, indent=2) + "\n", encoding="utf-8")
            validate_report(document, package, profile)
            manifest["artifacts"].append(artifact.name)
            save()
            if document["provenance"]["status"] != "stable":
                raise ValueError("compiler inputs or executable changed during measurement; artifact marked stale")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        print(error, file=sys.stderr)
        sys.exit(1)
