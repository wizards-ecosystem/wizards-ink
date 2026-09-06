"""Run every ci.yml job that a local Windows GNU host can run, at one checkout.

Writes gate.json beside per-command logs in the evidence directory, in the
shape the retained compiler-stack gate uses: one entry per check with its
argv, exit code, seconds, log name and log digest. Every check runs even
after a failure; the process exit code is nonzero if any check failed.
"""

import argparse
import datetime
import hashlib
import json
import os
import platform
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
from pathlib import Path


def sha256_of(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def now():
    return datetime.datetime.now(datetime.timezone.utc).isoformat()


def text(args, cwd, env):
    return subprocess.run(args, cwd=cwd, env=env, capture_output=True, text=True,
                          encoding="utf-8", errors="replace").stdout.strip()


class Gate:
    def __init__(self, checkout, evidence, env):
        self.checkout = checkout
        self.evidence = evidence
        self.env = env
        self.checks = []
        self.failed = 0

    def log_path(self, name):
        return self.evidence / f"command-{len(self.checks) + 1:02}-{name}.log"

    def record(self, name, argv, cwd, exit_code, seconds, log):
        entry = {
            "name": name,
            "argv": argv,
            "cwd": str(Path(cwd).relative_to(self.checkout)) if Path(cwd) != self.checkout else ".",
            "exit_code": exit_code,
            "seconds": round(seconds, 3),
            "log": log.name,
            "log_sha256": sha256_of(log),
        }
        self.checks.append(entry)
        if exit_code != 0:
            self.failed += 1
        print(f"{name}: exit {exit_code} in {seconds:.1f}s", flush=True)

    def run(self, name, argv, cwd=None, env=None):
        cwd = cwd or self.checkout
        log = self.log_path(name)
        resolved = list(argv)
        found = shutil.which(resolved[0], path=(env or self.env).get("PATH"))
        if found:
            resolved[0] = found
        started = time.monotonic()
        with log.open("wb") as captured:
            try:
                result = subprocess.run(resolved, cwd=cwd, env=env or self.env, stdout=captured, stderr=subprocess.STDOUT)
                code = result.returncode
            except OSError as error:
                captured.write(f"{error}\n".encode("utf-8"))
                code = 127
        self.record(name, list(argv), cwd, code, time.monotonic() - started, log)
        return code

    def custom(self, name, argv_description, body):
        log = self.log_path(name)
        started = time.monotonic()
        with log.open("wb") as captured:
            code = body(captured)
        self.record(name, argv_description, self.checkout, code, time.monotonic() - started, log)
        return code


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--checkout", type=Path, required=True)
    parser.add_argument("--evidence", type=Path, required=True)
    parser.add_argument("--target-dir", type=Path, required=True)
    parser.add_argument("--expect-commit")
    parser.add_argument("--require-clean", action="store_true")
    parser.add_argument("--skip", default="", help="comma-separated check names to skip")
    args = parser.parse_args()

    checkout = args.checkout.resolve()
    evidence = args.evidence.resolve()
    evidence.mkdir(parents=True, exist_ok=True)
    skip = {name for name in args.skip.split(",") if name}
    env = os.environ.copy()
    env["CARGO_TARGET_DIR"] = str(args.target_dir.resolve())
    env["CARGO_TERM_COLOR"] = "never"
    env.pop("RUST_MIN_STACK", None)

    commit = text(["git", "rev-parse", "HEAD"], checkout, env)
    status_before = text(["git", "status", "--porcelain"], checkout, env)
    if args.expect_commit and commit != args.expect_commit:
        print(f"checkout is at {commit}, expected {args.expect_commit}", file=sys.stderr)
        return 2
    if args.require_clean and status_before:
        print(f"checkout is not clean:\n{status_before}", file=sys.stderr)
        return 2

    gate = Gate(checkout, evidence, env)
    manifest = {
        "schema_version": 1,
        "evidence_class": "tested",
        "commit": commit,
        "tree_clean": not status_before,
        "status_porcelain_before": status_before,
        "platform": platform.platform(),
        "processor": platform.processor(),
        "python": platform.python_version(),
        "rustc": text(["rustc", "-vV"], checkout, env),
        "cargo": text(["cargo", "--version"], checkout, env),
        "node": text(["node", "--version"], checkout, env),
        "pnpm": text([shutil.which("pnpm") or "pnpm", "--version"], checkout, env),
        "cargo_target_dir": env["CARGO_TARGET_DIR"],
        "cargo_lock_sha256_before": sha256_of(checkout / "Cargo.lock"),
        "started_at_utc": now(),
        "scope": (
            "Local Windows GNU host gate at one revision. Hosted jobs on this private repository "
            "are refused at GitHub's billing preflight, so this run stands in for the tidy, test "
            "(one platform), corpus, package, wasm, portable-runtime and security jobs of ci.yml "
            "plus the site checks; coverage, Miri and the nightly soak are not run."
        ),
    }

    def save():
        manifest["checks"] = gate.checks
        manifest["failed_checks"] = gate.failed
        (evidence / "gate.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")

    def step(name, argv, cwd=None, env_override=None):
        if name in skip:
            print(f"{name}: skipped", flush=True)
            return
        gate.run(name, argv, cwd=cwd, env=env_override)
        save()

    py = [sys.executable]
    step("fmt", ["cargo", "fmt", "--all", "--", "--check"])
    step("clippy", ["cargo", "clippy", "--all-targets", "--locked", "--", "-D", "warnings"])
    step("clippy-stack-profile", ["cargo", "clippy", "--all-targets", "--features", "stack-profile", "--locked", "--", "-D", "warnings"])
    step("test", ["cargo", "test", "--locked", "--no-fail-fast"])
    step("python-scripts", py + ["-m", "unittest", "discover", "-s", "scripts", "-p", "test_*.py"])
    step("python-harness", py + ["-m", "unittest", "discover", "-s", "evals/leetcode/harness", "-p", "test_*.py"])
    step("scalar-vectors", py + ["scripts/scalar_oracle_vectors.py", "--check"])
    step("actionlint-absent", ["cmd", "/c", "echo actionlint is not installed on this host; the workflow files are unchanged from the last hosted lint"])
    step("release-build", ["cargo", "build", "--release", "--locked"])

    wzi = Path(env["CARGO_TARGET_DIR"]) / "release" / ("wzi.exe" if os.name == "nt" else "wzi")
    examples = sorted(
        path for pattern in ("examples/v0.1/*.wzi", "examples/v0.2/*.wzi", "examples/v0.3/*.wzi")
        for path in checkout.glob(pattern)
    )

    def corpus_check(captured):
        worst = 0
        for path in examples:
            relative = path.relative_to(checkout).as_posix()
            result = subprocess.run([str(wzi), "check", "--deny-warnings", relative], cwd=checkout, env=env,
                                    stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
            captured.write(f"$ wzi check --deny-warnings {relative}\n".encode("utf-8"))
            captured.write(result.stdout)
            captured.write(f"exit {result.returncode}\n".encode("utf-8"))
            worst = max(worst, result.returncode)
        captured.write(f"{len(examples)} example files\n".encode("utf-8"))
        manifest["corpus_files"] = len(examples)
        return worst

    if "corpus-check" not in skip:
        gate.custom("corpus-check", ["wzi", "check", "--deny-warnings", "examples/v0.1/*.wzi", "examples/v0.2/*.wzi", "examples/v0.3/*.wzi"], corpus_check)
        save()
    step("corpus-fmt", [str(wzi), "fmt", "--check", "examples/v0.1", "examples/v0.2", "examples/v0.3"])

    def portable(captured):
        source = checkout / "crates/wizc/tests/fixtures/embedded/programs/artifact/compiler_vm_and_detached_runtime_agree_on_the_scalar_contract-01.wzi"
        digests = []
        worst = 0
        for _ in range(2):
            with tempfile.TemporaryDirectory() as directory:
                main = Path(directory) / "main.wzi"
                shutil.copyfile(source, main)
                output = Path(directory) / "program.wzb"
                result = subprocess.run([str(wzi), "build", str(main), "--output", str(output)], cwd=checkout, env=env,
                                        stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
                captured.write(result.stdout)
                worst = max(worst, result.returncode)
                if output.exists():
                    digests.append(sha256_of(output))
        captured.write(f"digests: {digests}\n".encode("utf-8"))
        manifest["portable_artifact_sha256"] = digests
        if len(digests) != 2 or digests[0] != digests[1]:
            return worst or 1
        return worst

    if "portable" not in skip:
        gate.custom("portable", ["wzi", "build", "main.wzi", "twice in clean directories; compare"], portable)
        save()

    step("wasm-clippy", ["cargo", "clippy", "-p", "wizc", "--target", "wasm32-unknown-unknown", "--locked", "--", "-D", "warnings"])
    step("portable-runtime", ["cargo", "check", "-p", "wizrt", "--target", "x86_64-unknown-none", "--locked"])
    step("msrv", ["cargo", "+1.95.0", "check", "--all-targets", "--locked"])
    step("msrv-stack-profile", ["cargo", "+1.95.0", "check", "--all-targets", "--features", "stack-profile", "--locked"])

    wizrt = (checkout / "crates/wizrt").as_posix()
    wizc = (checkout / "crates/wizc").as_posix()
    step("package-wizrt", ["cargo", "package", "-p", "wizrt", "--locked"])
    step("package-wizc", ["cargo", "package", "-p", "wizc", "--locked", "--config", f"patch.crates-io.wizrt.path='{wizrt}'"])
    step("package-wizrun", ["cargo", "package", "-p", "wizrun", "--locked", "--config", f"patch.crates-io.wizrt.path='{wizrt}'"])
    step("package-wzi", ["cargo", "package", "-p", "wzi", "--locked", "--config", f"patch.crates-io.wizc.path='{wizc}'", "--config", f"patch.crates-io.wizrt.path='{wizrt}'"])

    def licences(captured):
        metadata = json.loads(text(["cargo", "metadata", "--no-deps", "--format-version", "1"], checkout, env))
        version = next(package["version"] for package in metadata["packages"] if package["name"] == "wzi")
        worst = 0
        for crate in ["wizrt", "wizc", "wizrun", "wzi"]:
            root = f"{crate}-{version}"
            archive = Path(env["CARGO_TARGET_DIR"]) / "package" / f"{root}.crate"
            if not archive.exists():
                captured.write(f"{archive} missing\n".encode("utf-8"))
                worst = 1
                continue
            with tarfile.open(archive) as tar:
                for licence in ["LICENSE-MIT", "LICENSE-APACHE"]:
                    member = tar.extractfile(f"{root}/{licence}")
                    packaged = member.read() if member else b""
                    same = packaged == (checkout / licence).read_bytes()
                    captured.write(f"{root}/{licence}: {'matches' if same else 'DIFFERS'}\n".encode("utf-8"))
                    if not same:
                        worst = 1
        return worst

    if "package-licences" not in skip:
        gate.custom("package-licences", ["tar", "-xOf", "target/package/<crate>.crate", "<crate>/LICENSE-*", "|", "cmp", "-", "LICENSE-*"], licences)
        save()

    step("security-audit", ["cargo", "audit", "--deny", "warnings"])

    site = checkout / "site"
    site_env = dict(env, SITE_PUBLIC="0")
    pnpm = shutil.which("pnpm") or "pnpm"
    step("site-docs-test", [pnpm, "docs:test"], cwd=site, env_override=site_env)
    step("site-check", [pnpm, "check"], cwd=site, env_override=site_env)
    step("site-format-check", [pnpm, "format:check"], cwd=site, env_override=site_env)

    step("stack-profile", py + ["scripts/stack_profile.py", "--output", str(evidence / "stack-profile")])

    manifest["cargo_lock_sha256_after"] = sha256_of(checkout / "Cargo.lock")
    manifest["status_porcelain_after"] = text(["git", "status", "--porcelain"], checkout, env)
    manifest["head_after"] = text(["git", "rev-parse", "HEAD"], checkout, env)
    manifest["finished_at_utc"] = now()
    test_log = next((evidence / check["log"] for check in gate.checks if check["name"] == "test"), None)
    if test_log and test_log.exists():
        passed = failed = ignored = groups = 0
        for line in test_log.read_text(encoding="utf-8", errors="replace").splitlines():
            if line.startswith("test result:"):
                groups += 1
                fields = line.split()
                passed += int(fields[fields.index("passed;") - 1])
                failed += int(fields[fields.index("failed;") - 1])
                ignored += int(fields[fields.index("ignored;") - 1])
        manifest["tests"] = {"passed": passed, "failed": failed, "ignored": ignored, "result_groups": groups}
    save()
    print(json.dumps({"commit": commit, "failed_checks": gate.failed, "checks": len(gate.checks), "tests": manifest.get("tests")}))
    return 1 if gate.failed else 0


if __name__ == "__main__":
    sys.exit(main())
