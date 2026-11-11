import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import tempfile
import textwrap
import time
import unittest
import uuid
from contextlib import contextmanager
from unittest import mock

import os_handoff_gate

from os_handoff_gate import (
    CANONICAL_WITNESS_FIXTURE,
    EXPECTED_OUTPUT,
    FIXTURE,
    GateFailure,
    TARGET_DRIVER_ITEMS,
    WITNESS_TEST_NAME,
    _drain,
    _require_completed,
    _tool_release,
    _witness_test_result,
    inspect_artifact,
    run_controlled,
    run_handoff_gate,
    validate_output,
    verify_runtime_seam,
)


REF = "refs/heads/main"


@contextmanager
def temporary_directory():
    if os.name != "nt":
        with tempfile.TemporaryDirectory(prefix="wizzy-handoff-") as path:
            yield path
        return
    base = Path(__file__).resolve().parents[1] / "target" / "os-handoff-tests"
    base.mkdir(parents=True, exist_ok=True)
    path = base / uuid.uuid4().hex
    path.mkdir()
    try:
        yield str(path)
    finally:
        shutil.rmtree(path, ignore_errors=True)


def git(*arguments, cwd=None):
    completed = subprocess.run(
        ["git", *map(str, arguments)],
        cwd=cwd,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        encoding="utf-8",
        check=False,
    )
    if completed.returncode != 0:
        raise AssertionError(
            f"git {' '.join(map(str, arguments))} failed: {completed.stderr.strip()}"
        )
    return completed.stdout.strip()


def write(path, source):
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(textwrap.dedent(source).lstrip(), encoding="utf-8")


def resolved_metadata(root):
    root = Path(root)
    names = ("wizrt", "wizrun", "wizrt-target-witness", "wizc")
    identifiers = {name: f"local#{name}" for name in names}
    manifests = {
        name: root / "crates" / name / "Cargo.toml" for name in names
    }
    targets = {
        "wizrt": [
            {
                "kind": ["lib"],
                "crate_types": ["lib"],
                "name": "wizrt",
                "src_path": str(root / "crates/wizrt/src/lib.rs"),
            }
        ],
        "wizrun": [
            {
                "kind": ["bin"],
                "crate_types": ["bin"],
                "name": "wizrun",
                "src_path": str(root / "crates/wizrun/src/main.rs"),
            }
        ],
        "wizrt-target-witness": [
            {
                "kind": ["lib"],
                "crate_types": ["lib"],
                "name": "wizrt_target_witness",
                "src_path": str(root / "crates/wizrt-target-witness/src/lib.rs"),
            },
            {
                "kind": ["test"],
                "crate_types": ["bin"],
                "name": "fixture",
                "src_path": str(
                    root / "crates/wizrt-target-witness/tests/fixture.rs"
                ),
            },
        ],
        "wizc": [
            {
                "kind": ["lib"],
                "crate_types": ["lib"],
                "name": "wizc",
                "src_path": str(root / "crates/wizc/src/lib.rs"),
            }
        ],
    }

    def dependency(name, kind=None):
        return {
            "name": name,
            "pkg": identifiers[name],
            "dep_kinds": [{"kind": kind, "target": None}],
        }

    return {
        "packages": [
            {
                "id": identifiers[name],
                "manifest_path": str(manifests[name]),
                "name": name,
                "targets": targets[name],
            }
            for name in names
        ],
        "resolve": {
            "nodes": [
                {"id": identifiers["wizrt"], "deps": []},
                {
                    "id": identifiers["wizrun"],
                    "deps": [dependency("wizrt")],
                },
                {
                    "id": identifiers["wizrt-target-witness"],
                    "deps": [dependency("wizrt"), dependency("wizc", "dev")],
                },
                {"id": identifiers["wizc"], "deps": []},
            ]
        },
        "version": 1,
    }


class Fixture:
    def __init__(self, root, mode="success"):
        self.root = Path(root)
        self.gate_root = self.root / "gate-root"
        self.seed = self.root / "seed"
        self.remote = self.root / "remote.git"
        self.tools = self.root / "tools"
        self.gate_root.mkdir()
        self.tools.mkdir()
        self._repository()
        self._tools(mode)

    def _repository(self):
        self.seed.mkdir()
        git("init", "--quiet", "-b", "main", cwd=self.seed)
        git("config", "user.name", "Handoff Test", cwd=self.seed)
        git("config", "user.email", "handoff@example.invalid", cwd=self.seed)
        write(
            self.seed / "Cargo.toml",
            """
            [workspace]
            resolver = "3"
            members = ["crates/wizrt", "crates/wizrun", "crates/wizrt-target-witness"]

            [workspace.dependencies]
            serde = "1"
            libc = "0.2"
            clap = "4"
            """,
        )
        write(self.seed / "Cargo.lock", "version = 4\n")
        write(
            self.seed / "rust-toolchain.toml",
            """
            [toolchain]
            channel = "1.97.1"
            profile = "minimal"
            components = ["rustfmt", "clippy"]
            targets = ["x86_64-unknown-none"]
            """,
        )
        write(
            self.seed / "crates/wizrt/Cargo.toml",
            """
            [package]
            name = "wizrt"
            version = "0.0.1"
            edition = "2024"

            [dependencies]
            """,
        )
        write(
            self.seed / "crates/wizrt/src/lib.rs",
            """
            #![no_std]
            #![forbid(unsafe_code)]

            extern crate alloc;

            mod driver;
            mod execute;

            pub use driver::{
                Completion, FailureKind, Fault, Handle, Request, RingOp, TargetDriver, Ticket,
            };

            pub const ARTIFACT_ABI: &str = "wizzy.bytecode-v1";
            pub const RUNTIME_ABI: &str = "wizzy.runtime-v1";
            pub const EFFECTS_ABI: &str = "wizzy.effects-v1";
            """,
        )
        write(
            self.seed / "crates/wizrt/src/driver.rs",
            "\n\n".join(TARGET_DRIVER_ITEMS) + "\n",
        )
        write(
            self.seed / "crates/wizrt/src/execute.rs",
            """
            use alloc::string::String;

            pub fn owned() -> String {
                String::new()
            }
            """,
        )
        write(
            self.seed / "crates/wizrun/Cargo.toml",
            """
            [package]
            name = "wizrun"
            version = "0.0.1"
            edition = "2024"

            [dependencies]
            wizrt = { path = "../wizrt" }
            """,
        )
        write(self.seed / "crates/wizrun/src/main.rs", "fn main() {}\n")
        write(
            self.seed / "crates/wizrt-target-witness/Cargo.toml",
            """
            [package]
            name = "wizrt-target-witness"
            version = "0.0.1"
            edition = "2024"

            [dependencies]
            wizrt = { path = "../wizrt" }

            [dev-dependencies]
            wizc = { path = "../wizc" }
            """,
        )
        write(
            self.seed / "crates/wizrt-target-witness/src/lib.rs",
            """
            #![no_std]

            extern crate alloc;

            pub struct BufferPlatform;

            impl wizrt::TargetDriver for BufferPlatform {}
            """,
        )
        write(
            self.seed / "crates/wizrt-target-witness/tests/fixture.rs",
            CANONICAL_WITNESS_FIXTURE,
        )
        write(
            self.seed / "crates/wizc/Cargo.toml",
            """
            [package]
            name = "wizc"
            version = "0.0.1"
            edition = "2024"

            [dependencies]
            serde.workspace = true

            [target.'cfg(unix)'.dependencies]
            libc.workspace = true
            """,
        )
        write(
            self.seed / "crates/wzi/Cargo.toml",
            """
            [package]
            name = "wzi"
            version = "0.0.1"
            edition = "2024"

            [dependencies]
            wizc = { path = "../wizc" }
            clap.workspace = true
            """,
        )
        write(
            self.seed / FIXTURE,
            """
            fn main() uses io {
                print("portable")
            }
            """,
        )
        write(self.seed / "tracked.txt", "unchanged\n")
        git("add", ".", cwd=self.seed)
        git(
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "--no-verify",
            "-m",
            "fixture",
            cwd=self.seed,
        )
        self.revision = git("rev-parse", "HEAD", cwd=self.seed)
        git("clone", "--quiet", "--bare", self.seed, self.remote, cwd=self.root)

    def _tools(self, mode):
        self.host = self.tools / "fake_host.py"
        write(
            self.host,
            f"""
            import pathlib
            import struct
            import sys

            MODE = {mode!r}
            role = sys.argv[1]
            arguments = sys.argv[2:]
            if role == "wzi":
                source = pathlib.Path(arguments[1])
                if not source.as_posix().endswith({FIXTURE!r}):
                    raise SystemExit(91)
                if 'print("portable")' not in source.read_text(encoding="utf-8"):
                    raise SystemExit(92)
                output = pathlib.Path(arguments[arguments.index("--output") + 1])
                marker = b"b" if MODE == "diverge" and pathlib.Path.cwd().name == "b" else b"a"
                length = 32
                output.write_bytes(struct.pack("<8sHHI", b"WIZART\\0\\0", 1, 0, length) + marker + bytes(15))
                raise SystemExit(0)
            if role == "wizrun":
                data = pathlib.Path(arguments[0]).read_bytes()
                if MODE != "accept-version" and int.from_bytes(data[8:10], "little") != 1:
                    sys.stderr.buffer.write(b"error: artifact version is unsupported\\n")
                    raise SystemExit(1)
                sys.stdout.buffer.write(b"portable\\n")
                raise SystemExit(0)
            raise SystemExit(97)
            """,
        )
        self.cargo = self.tools / "fake_cargo.py"
        write(
            self.cargo,
            f"""
            import json
            import os
            import pathlib
            import shlex
            import stat
            import sys
            import time

            MODE = {mode!r}
            HOST = pathlib.Path({str(self.host)!r})
            rustup_home = pathlib.Path(os.environ["RUSTUP_HOME"])
            installed = rustup_home / "toolchains" / "1.97.1" / "installed"
            if not installed.is_file():
                print("cargo did not run through the acquired toolchain", file=sys.stderr)
                raise SystemExit(93)
            if sys.argv[1:] == ["--version", "--verbose"]:
                release = "1.97.0" if MODE == "cargo-release-mismatch" else "1.97.1"
                print("cargo " + release + " (fake)\\nrelease: " + release)
                raise SystemExit(0)
            command = sys.argv[1] if len(sys.argv) > 1 else ""
            if command not in ("build", "fetch", "metadata", "test"):
                raise SystemExit(96)
            cargo_home = pathlib.Path(os.environ["CARGO_HOME"])
            fetched = cargo_home / "fetched.locked"
            if command == "fetch":
                if MODE == "fetch-abnormal":
                    print("scripted locked fetch failure", file=sys.stderr)
                    raise SystemExit(33)
                if any(cargo_home.iterdir()):
                    print("Cargo home was not empty before fetch", file=sys.stderr)
                    raise SystemExit(34)
                fetched.write_text("locked\\n", encoding="utf-8")
                raise SystemExit(0)
            if not fetched.is_file():
                print("build did not use fetched Cargo home", file=sys.stderr)
                raise SystemExit(35)
            if os.environ.get("CARGO_NET_OFFLINE") != "true":
                print("build was not offline", file=sys.stderr)
                raise SystemExit(36)
            if command == "metadata":
                root = pathlib.Path.cwd()
                names = ("wizrt", "wizrun", "wizrt-target-witness", "wizc")
                ids = {{name: "local#" + name for name in names}}
                paths = {{
                    "wizrt": "crates/wizrt/Cargo.toml",
                    "wizrun": "crates/wizrun/Cargo.toml",
                    "wizrt-target-witness": "crates/wizrt-target-witness/Cargo.toml",
                    "wizc": "crates/wizc/Cargo.toml",
                }}
                targets = {{
                    "wizrt": {{
                        "kind": ["lib"],
                        "crate_types": ["lib"],
                        "name": "wizrt",
                        "src_path": str(root / "crates/wizrt/src/lib.rs"),
                    }},
                    "wizrun": {{
                        "kind": ["bin"],
                        "crate_types": ["bin"],
                        "name": "wizrun",
                        "src_path": str(root / "crates/wizrun/src/main.rs"),
                    }},
                    "wizrt-target-witness": {{
                        "kind": ["lib"],
                        "crate_types": ["lib"],
                        "name": "wizrt_target_witness",
                        "src_path": str(root / "crates/wizrt-target-witness/src/lib.rs"),
                    }},
                    "wizc": {{
                        "kind": ["lib"],
                        "crate_types": ["lib"],
                        "name": "wizc",
                        "src_path": str(root / "crates/wizc/src/lib.rs"),
                    }},
                }}
                packages = [
                    {{
                        "id": ids[name],
                        "manifest_path": str(root / paths[name]),
                        "name": name,
                        "targets": [targets[name]],
                    }}
                    for name in names
                ]
                witness = next(
                    package
                    for package in packages
                    if package["name"] == "wizrt-target-witness"
                )
                witness["targets"].append(
                    {{
                        "kind": ["test"],
                        "crate_types": ["bin"],
                        "name": "fixture",
                        "src_path": str(
                            root / "crates/wizrt-target-witness/tests/fixture.rs"
                        ),
                    }}
                )
                normal = lambda name: {{"name": name, "pkg": ids[name], "dep_kinds": [{{"kind": None, "target": None}}]}}
                development = lambda name: {{"name": name, "pkg": ids[name], "dep_kinds": [{{"kind": "dev", "target": None}}]}}
                nodes = [
                    {{"id": ids["wizrt"], "deps": []}},
                    {{"id": ids["wizrun"], "deps": [normal("wizrt")]}},
                    {{"id": ids["wizrt-target-witness"], "deps": [normal("wizrt"), development("wizc")]}},
                    {{"id": ids["wizc"], "deps": []}},
                ]
                print(json.dumps({{"packages": packages, "resolve": {{"nodes": nodes}}, "version": 1}}))
                raise SystemExit(0)
            if MODE == "timeout":
                time.sleep(30)
            if MODE == "abnormal":
                print("scripted cargo failure", file=sys.stderr)
                raise SystemExit(23)
            if MODE == "witness-test-abnormal" and command == "test":
                print("scripted target-witness test failure", file=sys.stderr)
                raise SystemExit(31)
            if MODE == "target-build-abnormal" and "--target" in sys.argv:
                print("scripted bare-target build failure", file=sys.stderr)
                raise SystemExit(32)
            target = pathlib.Path(os.environ["CARGO_TARGET_DIR"])
            if command == "build" and "wzi" in sys.argv and "wizrun" in sys.argv:
                release = target / "release"
                release.mkdir(parents=True, exist_ok=True)
                for name in ("wzi", "wizrun"):
                    if os.name == "nt":
                        path = release / (name + ".cmd")
                        path.write_text(
                            '@echo off\\r\\n"' + sys.executable + '" "' + str(HOST) + '" ' + name + ' %*\\r\\n',
                            encoding="utf-8",
                        )
                    else:
                        path = release / name
                        path.write_text(
                            "#!/bin/sh\\nexec " + shlex.quote(sys.executable) + " " + shlex.quote(str(HOST)) + " " + name + ' "$@"\\n',
                            encoding="utf-8",
                        )
                        path.chmod(path.stat().st_mode | stat.S_IXUSR)
            if command == "test":
                print("running 1 test")
                print("test allocation_only_adapter_runs_the_compiler_fixture ... ok")
                print()
                print("test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s")
            if MODE == "mutate":
                pathlib.Path("tracked.txt").write_text("mutated\\n", encoding="utf-8")
            """,
        )
        self.rustc = self.tools / "fake_rustc.py"
        write(
            self.rustc,
            f"""
            import os
            import pathlib
            import sys
            MODE = {mode!r}
            rustup_home = pathlib.Path(os.environ["RUSTUP_HOME"])
            installed = rustup_home / "toolchains" / "1.97.1" / "installed"
            if not installed.is_file():
                print("rustc did not run through the acquired toolchain", file=sys.stderr)
                raise SystemExit(94)
            if sys.argv[1:] == ["--version", "--verbose"]:
                release = "1.97.0" if MODE == "rustc-release-mismatch" else "1.97.1"
                print("rustc " + release + " (fake)\\nbinary: rustc\\nrelease: " + release)
                raise SystemExit(0)
            raise SystemExit(95)
            """,
        )
        self.rustup = self.tools / "fake_rustup.py"
        write(
            self.rustup,
            f"""
            import os
            import pathlib
            import subprocess
            import sys

            MODE = {mode!r}
            CARGO = pathlib.Path({str(self.cargo)!r})
            RUSTC = pathlib.Path({str(self.rustc)!r})
            rustup_home = pathlib.Path(os.environ["RUSTUP_HOME"])
            installed = rustup_home / "toolchains" / "1.97.1" / "installed"
            arguments = sys.argv[1:]
            if arguments == ["--version"]:
                if not installed.is_file():
                    print("rustup version ran before explicit acquisition", file=sys.stderr)
                    raise SystemExit(42)
                print("rustup 1.28.2 (fake)")
                raise SystemExit(0)
            expected_install = [
                "toolchain",
                "install",
                "1.97.1",
                "--profile",
                "minimal",
                "--component",
                "rustfmt,clippy",
                "--target",
                "x86_64-unknown-none",
                "--no-self-update",
            ]
            if arguments == expected_install:
                if any(rustup_home.iterdir()):
                    print("Rustup home was not empty before acquisition", file=sys.stderr)
                    raise SystemExit(38)
                if MODE == "rustup-install-abnormal":
                    print("scripted toolchain acquisition failure", file=sys.stderr)
                    raise SystemExit(37)
                installed.parent.mkdir(parents=True)
                installed.write_text("installed\\n", encoding="utf-8")
                raise SystemExit(0)
            if arguments[:2] == ["run", "1.97.1"] and len(arguments) >= 3:
                if not installed.is_file():
                    print("pinned toolchain was not acquired", file=sys.stderr)
                    raise SystemExit(39)
                tools = {{"cargo": CARGO, "rustc": RUSTC}}
                tool = tools.get(arguments[2])
                if tool is None:
                    raise SystemExit(40)
                completed = subprocess.run(
                    [sys.executable, str(tool), *arguments[3:]],
                    check=False,
                )
                raise SystemExit(completed.returncode)
            print("unexpected rustup invocation: " + repr(arguments), file=sys.stderr)
            raise SystemExit(41)
            """,
        )

    @property
    def output(self):
        return self.gate_root / "target" / "handoff"

    def run(self, **overrides):
        arguments = {
            "git": "git",
            "rustup": [sys.executable, str(self.rustup)],
            "environment": os.environ,
        }
        arguments.update(overrides)
        return run_handoff_gate(
            self.gate_root,
            self.output,
            self.revision,
            self.remote,
            REF,
            **arguments,
        )

    def retained(self):
        return json.loads((self.output / "execution.json").read_text(encoding="utf-8"))

    def verify_retained_digest(self):
        report = (self.output / "execution.json").read_bytes()
        expected = hashlib.sha256(report).hexdigest() + "  execution.json\n"
        return (self.output / "execution.sha256").read_text(encoding="ascii") == expected


class ValidationTests(unittest.TestCase):
    def test_capture_failure_is_recorded_and_rejected(self):
        class FailedStream:
            def read(self, _size):
                raise OSError("injected read failure")

        with temporary_directory() as directory:
            temporary = Path(directory) / "capture.tmp"
            state = {}
            _drain(FailedStream(), temporary, 1024, state)
            self.assertIn("injected read failure", state["stream_error"])
            run = {
                "spawn_error": None,
                "timed_out": False,
                "forced_process_tree_cleanup": False,
                "live_processes": [],
                "process_tree_cleanup_required": False,
                "stdout": {"stream_error": state["stream_error"], "truncated": False},
                "stderr": {"stream_error": None, "truncated": False},
            }
            with self.assertRaisesRegex(GateFailure, "stdout capture failed"):
                _require_completed(run, "capture-test")

    def test_witness_result_requires_one_named_passing_test(self):
        valid = (
            b"running 1 test\n"
            b"test allocation_only_adapter_runs_the_compiler_fixture ... ok\n\n"
            b"test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; "
            b"0 filtered out; finished in 0.00s\n"
        )
        self.assertEqual(_witness_test_result(valid)["passed"], 1)
        with self.assertRaisesRegex(GateFailure, "did not execute exactly"):
            _witness_test_result(b"running 0 tests\n")

    def test_output_must_be_a_proper_child_of_target(self):
        with temporary_directory() as directory:
            root = Path(directory).resolve()
            self.assertEqual(
                validate_output(root, root / "target" / "handoff"),
                root / "target" / "handoff",
            )
            for invalid in (root, root / "target", root.parent / "outside"):
                with self.subTest(invalid=invalid):
                    with self.assertRaises(ValueError):
                        validate_output(root, invalid)

    def test_output_path_rejects_a_link_without_removing_its_target(self):
        with temporary_directory() as directory:
            root = Path(directory).resolve()
            victim = root / "target" / "victim"
            victim.mkdir(parents=True)
            marker = victim / "keep.txt"
            marker.write_text("keep\n", encoding="utf-8")
            linked = root / "target" / "linked"
            linked.symlink_to(victim, target_is_directory=True)
            with self.assertRaisesRegex(ValueError, "must not contain a link"):
                validate_output(root, linked)
            self.assertEqual(marker.read_text(encoding="utf-8"), "keep\n")

    def test_artifact_header_requires_exact_version_and_length(self):
        with temporary_directory() as directory:
            path = Path(directory) / "fixture.wzb"
            path.write_bytes(b"WIZART\0\0\x01\0\0\0\x10\0\0\0")
            record = inspect_artifact(path)
            self.assertEqual(record["major"], 1)
            self.assertEqual(record["bytes"], 16)
            path.write_bytes(path.read_bytes()[:-1])
            with self.assertRaisesRegex(ValueError, "shorter|length"):
                inspect_artifact(path)

    def test_tool_release_requires_one_nonempty_field(self):
        self.assertEqual(_tool_release("cargo fake\nrelease: 1.97.1\n", "cargo"), "1.97.1")
        for output in (
            "cargo fake\n",
            "cargo fake\nrelease:\n",
            "release: 1.97.1\nrelease: 1.97.1\n",
        ):
            with self.subTest(output=output):
                with self.assertRaisesRegex(GateFailure, "exactly one nonempty release"):
                    _tool_release(output, "cargo")


class HandoffGateTests(unittest.TestCase):
    def fixture(self, directory, mode="success"):
        return Fixture(Path(directory), mode)

    def test_two_clean_fetched_builds_produce_one_versioned_detached_result(self):
        with temporary_directory() as directory:
            fixture = self.fixture(directory)
            before = git("status", "--porcelain=v1", cwd=fixture.seed)
            report = fixture.run()
            self.assertEqual(report["status"], "pass", report["failure"])
            self.assertEqual(report, fixture.retained())
            self.assertTrue(fixture.verify_retained_digest())
            self.assertEqual(
                report["platform"],
                {"machine": platform.machine(), "system": platform.system()},
            )
            self.assertEqual(report["python"], platform.python_version())
            self.assertEqual(report["configuration"]["fixture"], FIXTURE)
            self.assertNotIn("\\", report["configuration"]["fixture"])
            checkout_environment = report["configuration"]["checkout_environment"]
            self.assertEqual(checkout_environment["PATH"], os.environ["PATH"])
            self.assertNotIn("RUSTFLAGS", checkout_environment)
            self.assertEqual(report["provenance"]["remote"]["resolved_revision"], fixture.revision)
            self.assertEqual(report["provenance"]["rust_toolchain"], "1.97.1")
            acquisition = report["provenance"]["toolchain_acquisition"]
            self.assertTrue(acquisition["completed"])
            self.assertTrue(acquisition["fresh_rustup_home"])
            self.assertEqual(acquisition["rustup_home"], "rustup-home")
            self.assertEqual(acquisition["toolchain"], "1.97.1")
            self.assertEqual(acquisition["profile"], "minimal")
            self.assertEqual(acquisition["components"], ["rustfmt", "clippy"])
            self.assertEqual(acquisition["targets"], ["x86_64-unknown-none"])
            self.assertEqual(
                acquisition["command"],
                [
                    sys.executable,
                    str(fixture.rustup),
                    "toolchain",
                    "install",
                    "1.97.1",
                    "--profile",
                    "minimal",
                    "--component",
                    "rustfmt,clippy",
                    "--target",
                    "x86_64-unknown-none",
                    "--no-self-update",
                ],
            )
            self.assertEqual(
                acquisition["environment"]["RUSTUP_HOME"],
                str((fixture.output / "rustup-home").resolve()),
            )
            self.assertEqual(
                report["provenance"]["tools"]["rustup"]["output"],
                "rustup 1.28.2 (fake)",
            )
            self.assertEqual(report["provenance"]["tools"]["cargo"]["release"], "1.97.1")
            self.assertEqual(report["provenance"]["tools"]["rustc"]["release"], "1.97.1")
            dependency_fetch = report["provenance"]["dependency_fetch"]
            self.assertEqual(dependency_fetch["command"][-2:], ["fetch", "--locked"])
            self.assertTrue(dependency_fetch["completed"])
            self.assertTrue(dependency_fetch["fresh_cargo_home"])
            self.assertEqual(dependency_fetch["cargo_home"], "cargo-home")
            self.assertNotIn("CARGO_NET_OFFLINE", dependency_fetch["environment"])
            self.assertEqual(
                dependency_fetch["environment"]["CARGO_HOME"],
                str((fixture.output / "cargo-home").resolve()),
            )
            seam = report["provenance"]["runtime_seam"]
            self.assertEqual(seam["target"], "x86_64-unknown-none")
            self.assertEqual(seam["target_witness"]["production_dependencies"], ["wizrt"])
            self.assertEqual(seam["target_witness"]["dev_dependencies"], ["wizc"])
            self.assertEqual(seam["target_witness"]["shared_fixture"], FIXTURE)
            self.assertEqual(
                seam["target_witness"]["shared_fixture_sha256"],
                report["provenance"]["fixture_sha256"],
            )
            self.assertEqual(len(report["builds"]), 2)
            self.assertTrue(all(build["source_clean"] for build in report["builds"]))
            for build in report["builds"]:
                self.assertEqual(
                    build["commands"]["target_witness_test"][-6:],
                    ["--test", "fixture", "--locked", "--", "--exact", WITNESS_TEST_NAME],
                )
                self.assertEqual(build["witness_test"], {"name": WITNESS_TEST_NAME, "passed": 1})
                self.assertIn("wizrt-target-witness", build["commands"]["target_runtime"])
                self.assertTrue(Path(build["commands"]["artifact"][2]).as_posix().endswith(FIXTURE))
                self.assertEqual(
                    build["environment"]["CARGO_HOME"],
                    dependency_fetch["environment"]["CARGO_HOME"],
                )
                self.assertEqual(build["environment"]["CARGO_NET_OFFLINE"], "true")
                self.assertEqual(
                    build["environment"]["RUSTUP_HOME"],
                    acquisition["environment"]["RUSTUP_HOME"],
                )
            fetch_runs = [run for run in report["runs"] if run["label"] == "cargo-fetch-locked"]
            self.assertEqual(len(fetch_runs), 1)
            self.assertEqual(fetch_runs[0]["exit_code"], 0)
            rust_tool_runs = [
                run
                for run in report["runs"]
                if run["label"].startswith(("tool-cargo", "tool-rustc", "cargo-", "build-"))
            ]
            for run in rust_tool_runs:
                self.assertEqual(
                    run["argv"][:4],
                    [sys.executable, str(fixture.rustup), "run", "1.97.1"],
                )
            labels = [run["label"] for run in report["runs"]]
            for name in ("a", "b"):
                longpaths = next(
                    run for run in report["runs"] if run["label"] == f"checkout-{name}-longpaths"
                )
                self.assertEqual(longpaths["argv"][-3:], ["config", "core.longpaths", "true"])
                self.assertLess(
                    labels.index(f"checkout-{name}-longpaths"),
                    labels.index(f"checkout-{name}-detach"),
                )
                self.assertTrue((fixture.output / "sources" / name / FIXTURE).is_file())
            witness_runs = [
                run for run in report["runs"] if run["label"].endswith("target-witness-test")
            ]
            self.assertEqual(len(witness_runs), 2)
            self.assertTrue(all(run["exit_code"] == 0 for run in witness_runs))
            self.assertTrue(report["comparison"]["artifact_bytes_identical"])
            self.assertTrue(report["comparison"]["unsupported_version_rejected"])
            rejected = [
                run for run in report["runs"] if run["label"].endswith("reject-version")
            ]
            self.assertEqual(len(rejected), 2)
            self.assertTrue(all(run["exit_code"] == 1 for run in rejected))
            self.assertTrue(
                all(build["version_rejection"]["major"] == 2 for build in report["builds"])
            )
            self.assertEqual(
                report["comparison"]["detached_output_sha256"],
                hashlib.sha256(EXPECTED_OUTPUT).hexdigest(),
            )
            self.assertEqual(git("status", "--porcelain=v1", cwd=fixture.seed), before)
            self.assertEqual((fixture.seed / "tracked.txt").read_text(encoding="utf-8"), "unchanged\n")

    def test_detached_runtime_must_reject_an_unsupported_artifact_version(self):
        with temporary_directory() as directory:
            fixture = self.fixture(directory, "accept-version")
            report = fixture.run()
            self.assertEqual(report["status"], "fail")
            self.assertIn("accepted unsupported artifact version 2.0", report["failure"])
            rejected = next(
                run for run in report["runs"] if run["label"] == "artifact-a-reject-version"
            )
            self.assertEqual(rejected["exit_code"], 0)
            self.assertEqual(report["builds"], [])
            self.assertTrue(fixture.verify_retained_digest())

    def test_target_witness_must_include_the_gate_fixture(self):
        with temporary_directory() as directory:
            fixture = self.fixture(directory)
            alternate = fixture.seed / "crates/wizc/tests/fixtures/alternate.wzi"
            write(alternate, 'fn main() uses io { print("different") }\n')
            witness = fixture.seed / "crates/wizrt-target-witness/tests/fixture.rs"
            source = witness.read_text(encoding="utf-8").replace(
                "../../wizc/tests/fixtures/embedded/programs/artifact/"
                "compiler_vm_and_detached_runtime_agree_on_the_scalar_contract-01.wzi",
                "../../wizc/tests/fixtures/alternate.wzi",
            )
            witness.write_text(source, encoding="utf-8")
            with self.assertRaisesRegex(GateFailure, "complete canonical"):
                verify_runtime_seam(fixture.seed)

    def test_target_witness_comment_decoys_do_not_prove_execution(self):
        with temporary_directory() as directory:
            fixture = self.fixture(directory)
            witness = fixture.seed / "crates/wizrt-target-witness/tests/fixture.rs"
            write(
                witness,
                """
                // const PORTABLE_FIXTURE: &str = include_str!(
                //     "../../wizc/tests/fixtures/embedded/programs/artifact/compiler_vm_and_detached_runtime_agree_on_the_scalar_contract-01.wzi"
                // );
                // #[test]
                // fn decoy() {
                //     project::analyze_source("main", "main.wzi", PORTABLE_FIXTURE.to_owned());
                //     let bytes = wizc::artifact::build(&checked);
                //     wizrt::run(&bytes, &mut target);
                //     assert_eq!(target.stdout().as_bytes(), expected);
                // }
                """,
            )
            with self.assertRaisesRegex(GateFailure, "complete canonical"):
                verify_runtime_seam(fixture.seed)

    def test_target_witness_raw_string_decoys_do_not_prove_execution(self):
        with temporary_directory() as directory:
            fixture = self.fixture(directory)
            witness = fixture.seed / "crates/wizrt-target-witness/tests/fixture.rs"
            write(
                witness,
                f'''\
                const PORTABLE_FIXTURE: &str = include_str!("../../{FIXTURE.removeprefix('crates/')}");
                const DECOY: &str = r###"
                #[test]
                fn allocation_only_adapter_runs_the_compiler_fixture() {{
                    project::analyze_source("main", "main.wzi", PORTABLE_FIXTURE.to_owned());
                    wizc::artifact::build(&checked);
                    wizrt::run(&bytes, &mut target);
                    assert_eq!(target.stdout().as_bytes(), expected);
                }}
                "###;
                ''',
            )
            with self.assertRaisesRegex(GateFailure, "complete canonical"):
                verify_runtime_seam(fixture.seed)

    def test_target_witness_body_comment_decoys_do_not_prove_execution(self):
        with temporary_directory() as directory:
            fixture = self.fixture(directory)
            witness = fixture.seed / "crates/wizrt-target-witness/tests/fixture.rs"
            write(
                witness,
                """
                const PORTABLE_FIXTURE: &str = include_str!(
                    "../../wizc/tests/fixtures/embedded/programs/artifact/compiler_vm_and_detached_runtime_agree_on_the_scalar_contract-01.wzi"
                );

                #[test]
                fn allocation_only_adapter_runs_the_compiler_fixture() {
                    // project::analyze_source("main", "main.wzi", PORTABLE_FIXTURE.to_owned());
                    // project::check_modules(&modules, 0);
                    // wizc::vm::run_main(&checked, &units, Vec::new(), 1, &mut expected);
                    // let bytes = wizc::artifact::build(&checked, &units);
                    // let mut target = BufferPlatform::default();
                    // wizrt::run(&bytes, &mut target);
                    // assert_eq!(target.stdout().as_bytes(), expected);
                }
                """,
            )
            with self.assertRaisesRegex(GateFailure, "complete canonical"):
                verify_runtime_seam(fixture.seed)

    def test_target_witness_body_string_decoys_do_not_prove_execution(self):
        with temporary_directory() as directory:
            fixture = self.fixture(directory)
            witness = fixture.seed / "crates/wizrt-target-witness/tests/fixture.rs"
            write(
                witness,
                """
                const PORTABLE_FIXTURE: &str = include_str!(
                    "../../wizc/tests/fixtures/embedded/programs/artifact/compiler_vm_and_detached_runtime_agree_on_the_scalar_contract-01.wzi"
                );

                #[test]
                fn allocation_only_adapter_runs_the_compiler_fixture() {
                    let _ = r###"
                    project::analyze_source("main", "main.wzi", PORTABLE_FIXTURE.to_owned());
                    project::check_modules(&modules, 0);
                    wizc::vm::run_main(&checked, &units, Vec::new(), 1, &mut expected);
                    let bytes = wizc::artifact::build(&checked, &units);
                    let mut target = BufferPlatform::default();
                    wizrt::run(&bytes, &mut target);
                    assert_eq!(target.stdout().as_bytes(), expected);
                    "###;
                }
                """,
            )
            with self.assertRaisesRegex(GateFailure, "complete canonical"):
                verify_runtime_seam(fixture.seed)

    def test_target_witness_dead_branch_does_not_prove_execution(self):
        with temporary_directory() as directory:
            fixture = self.fixture(directory)
            witness = fixture.seed / "crates/wizrt-target-witness/tests/fixture.rs"
            source = witness.read_text(encoding="utf-8")
            source = source.replace(
                "fn allocation_only_adapter_runs_the_compiler_fixture() {\n",
                "fn allocation_only_adapter_runs_the_compiler_fixture() {\n    if false {\n",
                1,
            )
            closing = source.rfind("}")
            source = source[:closing] + "    }\n" + source[closing:]
            witness.write_text(source, encoding="utf-8")
            with self.assertRaisesRegex(GateFailure, "complete canonical"):
                verify_runtime_seam(fixture.seed)

    def test_target_witness_cannot_replace_the_compiler_oracle(self):
        with temporary_directory() as directory:
            fixture = self.fixture(directory)
            witness = fixture.seed / "crates/wizrt-target-witness/tests/fixture.rs"
            source = witness.read_text(encoding="utf-8").replace(
                "wizrt::run(&bytes, &mut target).unwrap();",
                "wizrt::run(&bytes, &mut target).unwrap();\n"
                "    expected = target.stdout().as_bytes().to_vec();",
            )
            witness.write_text(source, encoding="utf-8")
            with self.assertRaisesRegex(GateFailure, "complete canonical"):
                verify_runtime_seam(fixture.seed)

    def test_target_witness_rejects_cfg_macro_and_local_shadowing(self):
        mutations = {
            "cfg": lambda source: source.replace(
                "use wizc::project;",
                "#[cfg(any())]\nuse wizc::project;",
            ),
            "macro": lambda source: source.replace(
                "use wizc::project;",
                "use wizc::project;\n"
                "macro_rules! assert_eq { ($left:expr, $right:expr) => {}; }",
            ),
            "module": lambda source: source.replace(
                "use wizc::project;",
                "mod project { pub use wizc::project::*; }",
            ),
            "type": lambda source: source.replace(
                "use wizc::interp::ModuleUnit;",
                "type ModuleUnit<'a> = wizc::interp::ModuleUnit<'a>;",
            ),
        }
        for name, mutate in mutations.items():
            with self.subTest(name=name), temporary_directory() as directory:
                fixture = self.fixture(directory)
                witness = fixture.seed / "crates/wizrt-target-witness/tests/fixture.rs"
                source = mutate(witness.read_text(encoding="utf-8"))
                witness.write_text(source, encoding="utf-8")
                with self.assertRaisesRegex(GateFailure, "complete canonical"):
                    verify_runtime_seam(fixture.seed)

    def test_target_witness_preserves_literals_and_token_boundaries(self):
        mutations = {
            "literal": lambda source: source.replace(
                'assert_eq!(target.stdout(), "portable\\n");',
                'assert_eq!(target.stdout(), "portable");',
            ),
            "token-boundary": lambda source: source.replace(
                "Vec<ModuleUnit<'_>>",
                "Vec<ModuleUnit<'_> >",
            ),
        }
        for name, mutate in mutations.items():
            with self.subTest(name=name), temporary_directory() as directory:
                fixture = self.fixture(directory)
                witness = fixture.seed / "crates/wizrt-target-witness/tests/fixture.rs"
                original = witness.read_text(encoding="utf-8")
                source = mutate(original)
                self.assertNotEqual(source, original)
                witness.write_text(source, encoding="utf-8")
                with self.assertRaisesRegex(GateFailure, "complete canonical"):
                    verify_runtime_seam(fixture.seed)

    def test_manifest_cannot_redirect_the_target_witness_test(self):
        with temporary_directory() as directory:
            fixture = self.fixture(directory)
            manifest = fixture.seed / "crates/wizrt-target-witness/Cargo.toml"
            source = manifest.read_text(encoding="utf-8").replace(
                'edition = "2024"',
                'edition = "2024"\nautotests = false',
            )
            source += '\n[[test]]\nname = "fixture"\npath = "tests/redirected.rs"\n'
            manifest.write_text(source, encoding="utf-8")
            write(fixture.seed / "crates/wizrt-target-witness/tests/redirected.rs", "")
            with self.assertRaisesRegex(GateFailure, "canonical target discovery"):
                verify_runtime_seam(fixture.seed)

    def test_manifests_cannot_redirect_canonical_production_targets(self):
        controls = {
            "wizrt-lib": (
                "crates/wizrt/Cargo.toml",
                '\n[lib]\nname = "wizrt"\npath = "src/redirected.rs"\n',
            ),
            "wizrun-bin": (
                "crates/wizrun/Cargo.toml",
                '\n[[bin]]\nname = "wizrun"\npath = "src/redirected.rs"\n',
            ),
            "witness-lib": (
                "crates/wizrt-target-witness/Cargo.toml",
                '\n[lib]\nname = "wizrt_target_witness"\npath = "src/redirected.rs"\n',
            ),
        }
        for name, (relative, control) in controls.items():
            with self.subTest(name=name), temporary_directory() as directory:
                fixture = self.fixture(directory)
                manifest = fixture.seed / relative
                manifest.write_text(
                    manifest.read_text(encoding="utf-8") + control,
                    encoding="utf-8",
                )
                with self.assertRaisesRegex(GateFailure, "explicit .* target"):
                    verify_runtime_seam(fixture.seed)

    def test_manifests_cannot_disable_automatic_production_targets(self):
        controls = {
            "wizrt": ("crates/wizrt/Cargo.toml", "autolib = false"),
            "wizrun": ("crates/wizrun/Cargo.toml", "autobins = false"),
            "witness": (
                "crates/wizrt-target-witness/Cargo.toml",
                "autolib = false",
            ),
        }
        for name, (relative, control) in controls.items():
            with self.subTest(name=name), temporary_directory() as directory:
                fixture = self.fixture(directory)
                manifest = fixture.seed / relative
                source = manifest.read_text(encoding="utf-8").replace(
                    'edition = "2024"',
                    f'edition = "2024"\n{control}',
                )
                manifest.write_text(source, encoding="utf-8")
                with self.assertRaisesRegex(GateFailure, "canonical target discovery"):
                    verify_runtime_seam(fixture.seed)

    def test_dependency_alias_cannot_impersonate_wizrt(self):
        with temporary_directory() as directory:
            fixture = self.fixture(directory)
            manifest = fixture.seed / "crates/wizrt-target-witness/Cargo.toml"
            source = manifest.read_text(encoding="utf-8").replace(
                'wizrt = { path = "../wizrt" }',
                'wizrt = { package = "wizc", path = "../wizc" }',
            )
            manifest.write_text(source, encoding="utf-8")
            with self.assertRaisesRegex(GateFailure, "resolves to the wrong package"):
                verify_runtime_seam(fixture.seed)

    def test_resolved_targets_must_use_canonical_kinds_names_and_paths(self):
        with temporary_directory() as directory:
            fixture = self.fixture(directory)
            metadata = resolved_metadata(fixture.seed)
            verify_runtime_seam(fixture.seed, metadata)
            packages = {package["name"]: package for package in metadata["packages"]}
            targets = (
                ("wizrt", "wizrt"),
                ("wizrun", "wizrun"),
                ("wizrt-target-witness", "wizrt_target_witness"),
                ("wizrt-target-witness", "fixture"),
            )
            for package_name, target_name in targets:
                with self.subTest(package=package_name, target=target_name):
                    target = next(
                        target
                        for target in packages[package_name]["targets"]
                        if target["name"] == target_name
                    )
                    canonical_source = target["src_path"]
                    target["src_path"] = str(
                        fixture.seed / "crates" / package_name / "redirected.rs"
                    )
                    with self.assertRaisesRegex(GateFailure, "redirected the canonical"):
                        verify_runtime_seam(fixture.seed, metadata)
                    target["src_path"] = canonical_source
            wizrun = next(
                target
                for target in packages["wizrun"]["targets"]
                if target["name"] == "wizrun"
            )
            for field, replacement in (
                ("kind", ["lib"]),
                ("crate_types", ["lib"]),
                ("name", "redirected"),
            ):
                with self.subTest(package="wizrun", field=field):
                    canonical = wizrun[field]
                    wizrun[field] = replacement
                    with self.assertRaisesRegex(GateFailure, "canonical wizrun"):
                        verify_runtime_seam(fixture.seed, metadata)
                    wizrun[field] = canonical

    def test_resolved_dependency_graph_must_point_at_wizrt(self):
        with temporary_directory() as directory:
            fixture = self.fixture(directory)
            metadata = resolved_metadata(fixture.seed)
            packages = {package["name"]: package for package in metadata["packages"]}
            identifiers = {name: package["id"] for name, package in packages.items()}
            wizrun = next(
                node
                for node in metadata["resolve"]["nodes"]
                if node["id"] == identifiers["wizrun"]
            )
            wizrun["deps"] = [
                {
                    "name": "wizc",
                    "pkg": identifiers["wizc"],
                    "dep_kinds": [{"kind": None, "target": None}],
                }
            ]
            with self.assertRaisesRegex(GateFailure, "unexpected wizrun dependency graph"):
                verify_runtime_seam(fixture.seed, metadata)

    def test_shipped_runtime_cannot_depend_on_a_host_tooling_crate(self):
        with temporary_directory() as directory:
            fixture = self.fixture(directory)
            metadata = resolved_metadata(fixture.seed)
            identifiers = {package["name"]: package["id"] for package in metadata["packages"]}
            metadata["packages"].append(
                {
                    "id": "local#wasmtime",
                    "manifest_path": str(fixture.seed / "wasmtime/Cargo.toml"),
                    "name": "wasmtime",
                    "targets": [],
                }
            )
            nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
            nodes[identifiers["wizrt"]]["deps"].append(
                {
                    "name": "wasmtime",
                    "pkg": "local#wasmtime",
                    "dep_kinds": [{"kind": None, "target": None}],
                }
            )
            metadata["resolve"]["nodes"].append({"id": "local#wasmtime", "deps": []})
            with self.assertRaisesRegex(GateFailure, "unexpected wizrt dependency graph"):
                verify_runtime_seam(fixture.seed, metadata)

    def test_shipped_runtime_must_forbid_unsafe_code(self):
        with temporary_directory() as directory:
            fixture = self.fixture(directory)
            library = fixture.seed / "crates/wizrt/src/lib.rs"
            library.write_text(
                library.read_text(encoding="utf-8").replace("#![forbid(unsafe_code)]\n", ""),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(GateFailure, "does not forbid unsafe code"):
                verify_runtime_seam(fixture.seed)
            library.write_text(
                library.read_text(encoding="utf-8") + "mod nested {\n#![forbid(unsafe_code)]\n}\n",
                encoding="utf-8",
            )
            with self.assertRaisesRegex(GateFailure, "does not forbid unsafe code"):
                verify_runtime_seam(fixture.seed)

    def test_shipped_runtime_source_cannot_contain_unsafe_code(self):
        with temporary_directory() as directory:
            fixture = self.fixture(directory)
            execute = fixture.seed / "crates/wizrt/src/execute.rs"
            execute.write_text(
                execute.read_text(encoding="utf-8") + "pub unsafe fn raw() {}\n",
                encoding="utf-8",
            )
            with self.assertRaisesRegex(GateFailure, "contains unsafe code"):
                verify_runtime_seam(fixture.seed)

    def test_target_driver_contract_is_closed_in_names_and_data(self):
        edits = {
            "request": ("fn spawn(&mut self, image: &[u8])", "fn var(&mut self, name: &str) -> Result<(), Fault>;\n    fn spawn(&mut self, image: &[u8])"),
            "parameter": ("fn monotonic(&mut self) -> Result<u64, Fault>;", "fn monotonic(&mut self, wall: bool) -> Result<u64, Fault>;"),
            "default body": ("fn bootstrap(&mut self) -> Result<Handle, Fault>;", "fn bootstrap(&mut self) -> Result<Handle, Fault> { Err(Fault::BadImage) }"),
            "ring op": ("Write { handle: Handle, data: Vec<u8> },", "Write { handle: Handle, data: Vec<u8> },\n    Open { path: Vec<u8> },"),
            "completion": ("Cancelled { ticket: Ticket },", "Cancelled { ticket: Ticket },\n    Env { name: Vec<u8> },"),
        }
        for label, (old, new) in edits.items():
            with self.subTest(label), temporary_directory() as directory:
                fixture = self.fixture(directory)
                driver = fixture.seed / "crates/wizrt/src/driver.rs"
                source = driver.read_text(encoding="utf-8")
                self.assertIn(old, source)
                driver.write_text(source.replace(old, new), encoding="utf-8")
                with self.assertRaisesRegex(GateFailure, "closed contract item"):
                    verify_runtime_seam(fixture.seed)

    def test_target_driver_contract_must_be_reexported_from_the_crate_root(self):
        with temporary_directory() as directory:
            fixture = self.fixture(directory)
            library = fixture.seed / "crates/wizrt/src/lib.rs"
            library.write_text(
                library.read_text(encoding="utf-8").replace("TargetDriver, Ticket", "Ticket"),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(GateFailure, "re-export exactly"):
                verify_runtime_seam(fixture.seed)

    def test_runtime_sources_cannot_redirect_module_sources(self):
        for label, line in (
            ("path", '#[path = "../elsewhere.rs"]\nmod hidden;\n'),
            ("include", 'include!("elsewhere.rs");\n'),
        ):
            with self.subTest(label), temporary_directory() as directory:
                fixture = self.fixture(directory)
                execute = fixture.seed / "crates/wizrt/src/execute.rs"
                execute.write_text(
                    execute.read_text(encoding="utf-8") + line, encoding="utf-8"
                )
                with self.assertRaisesRegex(GateFailure, "redirects module sources"):
                    verify_runtime_seam(fixture.seed)

    def test_host_tooling_budget_admits_wasmtime_and_refuses_anything_else(self):
        with temporary_directory() as directory:
            fixture = self.fixture(directory)
            workspace = fixture.seed / "Cargo.toml"
            original = workspace.read_text(encoding="utf-8")
            workspace.write_text(original.replace('serde = "1"', 'serde = { package = "wasmtime", version = "48" }'), encoding="utf-8")
            verify_runtime_seam(fixture.seed)
            for alias in ("serde", "libc", "clap"):
                workspace.write_text(
                    original.replace(
                        f'{alias} = ', f'{alias} = {{ package = "tokio", version = "1" }}\n#', 1
                    ),
                    encoding="utf-8",
                )
                with self.assertRaisesRegex(GateFailure, "depends on tokio"):
                    verify_runtime_seam(fixture.seed)
            workspace.write_text(original, encoding="utf-8")
            manifest = fixture.seed / "crates/wizc/Cargo.toml"
            manifest.write_text(
                manifest.read_text(encoding="utf-8")
                + '\n[target."cfg(windows)".dependencies]\ntokio = "1"\n',
                encoding="utf-8",
            )
            with self.assertRaisesRegex(GateFailure, "wizc .*depends on tokio"):
                verify_runtime_seam(fixture.seed)

    def test_commented_abi_token_cannot_hide_a_wrong_declaration(self):
        with temporary_directory() as directory:
            fixture = self.fixture(directory)
            library = fixture.seed / "crates/wizrt/src/lib.rs"
            source = library.read_text(encoding="utf-8").replace(
                'pub const ARTIFACT_ABI: &str = "wizzy.bytecode-v1";',
                '// pub const ARTIFACT_ABI: &str = "wizzy.bytecode-v1";\n'
                'pub const ARTIFACT_ABI: &str = "wizzy.bytecode-v2";',
            )
            library.write_text(source, encoding="utf-8")
            with self.assertRaisesRegex(GateFailure, "ABI tokens do not match"):
                verify_runtime_seam(fixture.seed)

    def test_raw_string_cannot_impersonate_no_std_source(self):
        with temporary_directory() as directory:
            fixture = self.fixture(directory)
            library = fixture.seed / "crates/wizrt/src/lib.rs"
            source = library.read_text(encoding="utf-8").replace(
                "#![no_std]", 'const DECOY: &str = r"#![no_std]";'
            )
            library.write_text(source, encoding="utf-8")
            with self.assertRaisesRegex(GateFailure, "not declared no_std"):
                verify_runtime_seam(fixture.seed)

    def test_manifest_cannot_redirect_the_runtime_build_script(self):
        with temporary_directory() as directory:
            fixture = self.fixture(directory)
            manifest = fixture.seed / "crates/wizrt/Cargo.toml"
            source = manifest.read_text(encoding="utf-8").replace(
                'edition = "2024"', 'edition = "2024"\nbuild = "host.rs"'
            )
            manifest.write_text(source, encoding="utf-8")
            write(fixture.seed / "crates/wizrt/host.rs", "fn main() {}\n")
            with self.assertRaisesRegex(GateFailure, "configure a host build script"):
                verify_runtime_seam(fixture.seed)

    def test_wizrun_cannot_add_an_explicit_or_implicit_build_script(self):
        for mode in ("configured", "implicit"):
            with self.subTest(mode=mode), temporary_directory() as directory:
                fixture = self.fixture(directory)
                if mode == "configured":
                    manifest = fixture.seed / "crates/wizrun/Cargo.toml"
                    source = manifest.read_text(encoding="utf-8").replace(
                        'edition = "2024"', 'edition = "2024"\nbuild = "host.rs"'
                    )
                    manifest.write_text(source, encoding="utf-8")
                    write(fixture.seed / "crates/wizrun/host.rs", "fn main() {}\n")
                    message = "configure a host build script"
                else:
                    write(fixture.seed / "crates/wizrun/build.rs", "fn main() {}\n")
                    message = "must not have a host build script"
                with self.assertRaisesRegex(GateFailure, message):
                    verify_runtime_seam(fixture.seed)


    def test_toolchain_release_mismatch_fails_before_dependency_fetch(self):
        for mode, tool in (
            ("cargo-release-mismatch", "cargo"),
            ("rustc-release-mismatch", "rustc"),
        ):
            with self.subTest(tool=tool), temporary_directory() as directory:
                fixture = self.fixture(directory, mode)
                report = fixture.run()
                self.assertEqual(report["status"], "fail")
                self.assertIn(f"{tool} release 1.97.0", report["failure"])
                self.assertIn("does not match pinned toolchain 1.97.1", report["failure"])
                self.assertEqual(
                    report["provenance"]["tools"][tool]["output"].splitlines()[-1],
                    "release: 1.97.0",
                )
                if tool == "rustc":
                    self.assertEqual(
                        report["provenance"]["tools"]["cargo"]["release"],
                        "1.97.1",
                    )
                self.assertNotIn("dependency_fetch", report["provenance"])
                self.assertFalse(
                    any(run["label"] == "cargo-fetch-locked" for run in report["runs"])
                )
                self.assertTrue(fixture.verify_retained_digest())

    def test_toolchain_config_rejects_unknown_top_level_fields(self):
        with temporary_directory() as directory:
            fixture = self.fixture(directory)
            toolchain = fixture.seed / "rust-toolchain.toml"
            toolchain.write_text(
                toolchain.read_text(encoding="utf-8")
                + "\n[toolchains]\nchannel = \"1.97.1\"\n",
                encoding="utf-8",
            )
            with self.assertRaisesRegex(
                GateFailure, "unsupported top-level field toolchains"
            ):
                os_handoff_gate._source_identity(fixture.seed)

    def test_toolchain_lists_reject_ambiguous_rustup_names(self):
        controls = {
            "components": (
                'components = ["rustfmt", "clippy"]',
                'components = ["rustfmt,clippy"]',
            ),
            "targets": (
                'targets = ["x86_64-unknown-none"]',
                'targets = ["x86_64-unknown-none other"]',
            ),
        }
        for name, (original, replacement) in controls.items():
            with self.subTest(name=name), temporary_directory() as directory:
                fixture = self.fixture(directory)
                toolchain = fixture.seed / "rust-toolchain.toml"
                toolchain.write_text(
                    toolchain.read_text(encoding="utf-8").replace(
                        original, replacement
                    ),
                    encoding="utf-8",
                )
                with self.assertRaisesRegex(
                    GateFailure, f"unique single-name {name}"
                ):
                    os_handoff_gate._source_identity(fixture.seed)

    def test_locked_dependency_fetch_failure_is_retained_before_builds(self):
        with temporary_directory() as directory:
            fixture = self.fixture(directory, "fetch-abnormal")
            report = fixture.run()
            self.assertEqual(report["status"], "fail")
            self.assertIn("cargo-fetch-locked exited with status 33", report["failure"])
            failed = next(run for run in report["runs"] if run["label"] == "cargo-fetch-locked")
            self.assertEqual(failed["exit_code"], 33)
            self.assertFalse(report["provenance"]["dependency_fetch"]["completed"])
            self.assertTrue(report["provenance"]["dependency_fetch"]["fresh_cargo_home"])
            self.assertEqual(report["builds"], [])
            stderr = fixture.output / failed["stderr"]["path"]
            self.assertIn("scripted locked fetch failure", stderr.read_text(encoding="utf-8"))
            self.assertTrue(fixture.verify_retained_digest())

    def test_toolchain_acquisition_failure_is_retained_before_dependency_fetch(self):
        with temporary_directory() as directory:
            fixture = self.fixture(directory, "rustup-install-abnormal")
            report = fixture.run()
            self.assertEqual(report["status"], "fail")
            self.assertIn("rustup-toolchain-install exited with status 37", report["failure"])
            acquisition = report["provenance"]["toolchain_acquisition"]
            self.assertFalse(acquisition["completed"])
            self.assertTrue(acquisition["fresh_rustup_home"])
            failed = next(
                run for run in report["runs"] if run["label"] == "rustup-toolchain-install"
            )
            self.assertEqual(failed["exit_code"], 37)
            stderr = fixture.output / failed["stderr"]["path"]
            self.assertIn(
                "scripted toolchain acquisition failure",
                stderr.read_text(encoding="utf-8"),
            )
            self.assertNotIn("dependency_fetch", report["provenance"])
            self.assertEqual(report["builds"], [])
            self.assertTrue(fixture.verify_retained_digest())

    def test_remote_ref_mismatch_fails_before_a_checkout_or_build(self):
        with temporary_directory() as directory:
            fixture = self.fixture(directory)
            requested = ("0" if fixture.revision[0] != "0" else "1") + fixture.revision[1:]
            report = run_handoff_gate(
                fixture.gate_root,
                fixture.output,
                requested,
                fixture.remote,
                REF,
                rustup=[sys.executable, str(fixture.rustup)],
            )
            self.assertEqual(report["status"], "fail")
            self.assertIn("not requested revision", report["failure"])
            self.assertEqual([run["label"] for run in report["runs"]], ["git-check-ref", "git-ls-remote"])
            self.assertTrue(fixture.verify_retained_digest())

    def test_divergent_artifacts_fail_with_both_hashes_retained(self):
        with temporary_directory() as directory:
            fixture = self.fixture(directory, "diverge")
            report = fixture.run()
            self.assertEqual(report["status"], "fail")
            self.assertIn("different artifact bytes", report["failure"])
            self.assertEqual(len(report["builds"]), 2)
            self.assertNotEqual(
                report["builds"][0]["artifact"]["sha256"],
                report["builds"][1]["artifact"]["sha256"],
            )
            self.assertEqual(report, fixture.retained())

    def test_abnormal_build_exit_is_retained_as_a_failure(self):
        with temporary_directory() as directory:
            fixture = self.fixture(directory, "abnormal")
            report = fixture.run()
            self.assertEqual(report["status"], "fail")
            self.assertIn("build-a-host exited with status 23", report["failure"])
            failed = next(run for run in report["runs"] if run["label"] == "build-a-host")
            self.assertEqual(failed["exit_code"], 23)
            self.assertFalse(failed["timed_out"])
            stderr = fixture.output / failed["stderr"]["path"]
            self.assertIn("scripted cargo failure", stderr.read_text(encoding="utf-8"))
            self.assertTrue(fixture.verify_retained_digest())

    def test_build_timeout_is_bounded_and_retained(self):
        with temporary_directory() as directory:
            fixture = self.fixture(directory, "timeout")
            report = fixture.run(build_timeout_seconds=5)
            self.assertEqual(report["status"], "fail")
            self.assertIn("build-a-host timed out", report["failure"])
            failed = next(run for run in report["runs"] if run["label"] == "build-a-host")
            self.assertTrue(failed["timed_out"])
            self.assertLess(failed["seconds"], 12)
            self.assertTrue(fixture.verify_retained_digest())

    def test_target_witness_test_abnormal_exit_fails_the_gate(self):
        with temporary_directory() as directory:
            fixture = self.fixture(directory, "witness-test-abnormal")
            report = fixture.run()
            self.assertEqual(report["status"], "fail")
            self.assertIn("build-a-target-witness-test exited with status 31", report["failure"])
            failed = next(
                run
                for run in report["runs"]
                if run["label"] == "build-a-target-witness-test"
            )
            self.assertEqual(failed["exit_code"], 31)
            self.assertTrue(fixture.verify_retained_digest())

    def test_bare_target_witness_build_abnormal_exit_fails_the_gate(self):
        with temporary_directory() as directory:
            fixture = self.fixture(directory, "target-build-abnormal")
            report = fixture.run()
            self.assertEqual(report["status"], "fail")
            self.assertIn("build-a-target-runtime exited with status 32", report["failure"])
            failed = next(
                run
                for run in report["runs"]
                if run["label"] == "build-a-target-runtime"
            )
            self.assertEqual(failed["exit_code"], 32)
            self.assertIn("wizrt-target-witness", failed["argv"])
            self.assertTrue(fixture.verify_retained_digest())

    def test_a_tool_that_mutates_tracked_source_is_rejected_and_cannot_touch_the_caller(self):
        with temporary_directory() as directory:
            fixture = self.fixture(directory, "mutate")
            report = fixture.run()
            self.assertEqual(report["status"], "fail")
            self.assertIn("changed during the handoff gate", report["failure"])
            self.assertEqual((fixture.seed / "tracked.txt").read_text(encoding="utf-8"), "unchanged\n")
            self.assertEqual(git("status", "--porcelain=v1", cwd=fixture.seed), "")
            self.assertEqual(
                (fixture.output / "sources" / "a" / "tracked.txt").read_text(encoding="utf-8"),
                "mutated\n",
            )
            self.assertTrue(fixture.verify_retained_digest())


class ControlledProcessTests(unittest.TestCase):
    def leaking_command(self, root, nested=False):
        heartbeat = root / "heartbeat"
        ready = root / "ready"
        descendant = root / "descendant.py"
        write(
            descendant,
            """
            from pathlib import Path
            import sys
            import time
            with open(sys.argv[1], "ab", buffering=0) as output:
                output.write(b"x")
                Path(sys.argv[2]).write_text("ready", encoding="utf-8")
                while True:
                    output.write(b"x")
                    time.sleep(0.01)
            """,
        )
        child = descendant
        arguments = [str(heartbeat), str(ready)]
        if nested:
            intermediate = root / "intermediate.py"
            write(
                intermediate,
                """
                import subprocess
                import sys
                process = subprocess.Popen([sys.executable, *sys.argv[1:]])
                raise SystemExit(0 if process.pid else 2)
                """,
            )
            child = intermediate
            arguments.insert(0, str(descendant))
        helper = root / "helper.py"
        write(
            helper,
            """
            from pathlib import Path
            import subprocess
            import sys
            import time
            process = subprocess.Popen([sys.executable, *sys.argv[1:]])
            ready = Path(sys.argv[-1])
            deadline = time.monotonic() + 3
            while not ready.is_file():
                if process.poll() not in (None, 0) or time.monotonic() >= deadline:
                    raise SystemExit(2)
                time.sleep(0.01)
            if len(sys.argv) > 4:
                process.wait(timeout=3)
            """,
        )
        return (
            [sys.executable, str(helper), str(child), *arguments],
            heartbeat,
        )

    def assert_heartbeat_stopped(self, heartbeat):
        size = heartbeat.stat().st_size
        self.assertGreater(size, 0)
        deadline = time.monotonic() + 0.5
        while time.monotonic() < deadline:
            time.sleep(0.05)
            self.assertEqual(heartbeat.stat().st_size, size)

    def run_leaking_command(self, root, nested=False):
        command, heartbeat = self.leaking_command(root, nested)
        result = run_controlled(
            command,
            root,
            os.environ,
            root / "stdout.log",
            root / "stderr.log",
            5,
        )
        return result, heartbeat

    def test_successful_parent_with_a_graceful_descendant_is_rejected(self):
        with temporary_directory() as directory:
            result, heartbeat = self.run_leaking_command(Path(directory))
            self.assertEqual(result["exit_code"], 0)
            self.assertTrue(result["process_tree_cleanup_required"])
            if os.name != "nt":
                self.assertFalse(result["forced_process_tree_cleanup"])
            with self.assertRaisesRegex(GateFailure, "required cleanup"):
                _require_completed(result, "graceful-descendant")
            self.assert_heartbeat_stopped(heartbeat)

    def test_a_descendant_that_outlives_its_command_briefly_is_still_reported(self):
        with temporary_directory() as directory:
            root = Path(directory)
            parent = root / "parent.py"
            write(
                parent,
                """
                import subprocess
                import sys
                subprocess.Popen(
                    [sys.executable, "-c", "import time; time.sleep(1.5)"],
                    stdin=subprocess.DEVNULL,
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.DEVNULL,
                )
                """,
            )
            result = run_controlled(
                [sys.executable, str(parent)],
                root,
                os.environ,
                root / "stdout.log",
                root / "stderr.log",
                5,
            )
            self.assertEqual(result["exit_code"], 0)
            self.assertTrue(result["process_tree_cleanup_required"])
            if os.name == "nt":
                self.assertEqual(
                    [process["image"].lower() for process in result["live_processes"]],
                    [Path(sys.executable).name.lower()],
                )
            with self.assertRaisesRegex(GateFailure, "required cleanup"):
                _require_completed(result, "brief-descendant")

    @unittest.skipUnless(os.name == "nt", "job objects are Windows only")
    def test_job_is_empty_once_every_listed_process_has_exited(self):
        with temporary_directory() as directory:
            for index in range(25):
                process, job = os_handoff_gate._start_windows_job_process(
                    [sys.executable, "-c", "pass"],
                    directory,
                    os.environ,
                    subprocess.DEVNULL,
                    subprocess.DEVNULL,
                    Path(directory) / f"release-{index}",
                )
                try:
                    process.wait()
                    self.assertTrue(job.wait_until_empty(10))
                    self.assertEqual(job.active_processes(), 0)
                finally:
                    job.close()

    def test_descendant_survives_an_exited_intermediate_but_is_still_rejected(self):
        with temporary_directory() as directory:
            result, heartbeat = self.run_leaking_command(Path(directory), nested=True)
            self.assertEqual(result["exit_code"], 0)
            self.assertTrue(result["process_tree_cleanup_required"])
            with self.assertRaisesRegex(GateFailure, "required cleanup"):
                _require_completed(result, "nested-descendant")
            self.assert_heartbeat_stopped(heartbeat)

    def test_persistent_process_control_failure_still_reaps_the_descendant(self):
        with temporary_directory() as directory:
            root = Path(directory)

            def fail(*_arguments):
                raise OSError("injected persistent process-control failure")

            target = (
                mock.patch.object(
                    os_handoff_gate._WindowsJob, "active_processes", fail
                )
                if os.name == "nt"
                else mock.patch.object(
                    os_handoff_gate, "_process_group_exists", fail
                )
            )
            with target:
                result, heartbeat = self.run_leaking_command(root)
            self.assertIn(
                "injected persistent process-control failure", result["control_error"]
            )
            with self.assertRaisesRegex(GateFailure, "process control failed"):
                _require_completed(result, "control-failure")
            self.assert_heartbeat_stopped(heartbeat)

    def test_interruption_after_parent_exit_still_reaps_the_descendant(self):
        with temporary_directory() as directory:
            root = Path(directory)
            command, heartbeat = self.leaking_command(root)
            original = (
                os_handoff_gate._WindowsJob.active_processes
                if os.name == "nt"
                else os_handoff_gate._process_group_exists
            )
            interrupted = False

            def interrupt_once(*arguments):
                nonlocal interrupted
                if not interrupted:
                    interrupted = True
                    raise KeyboardInterrupt("injected interruption")
                return original(*arguments)

            target = (
                mock.patch.object(
                    os_handoff_gate._WindowsJob, "active_processes", interrupt_once
                )
                if os.name == "nt"
                else mock.patch.object(
                    os_handoff_gate, "_process_group_exists", interrupt_once
                )
            )
            with target, self.assertRaisesRegex(KeyboardInterrupt, "injected interruption"):
                run_controlled(
                    command,
                    root,
                    os.environ,
                    root / "stdout.log",
                    root / "stderr.log",
                    5,
                )
            self.assert_heartbeat_stopped(heartbeat)


if __name__ == "__main__":
    unittest.main()
