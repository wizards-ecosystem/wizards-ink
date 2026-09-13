import hashlib
import json
import os
from pathlib import Path
import signal
import stat
import subprocess
import sys
import tempfile
import time
from types import SimpleNamespace
import unittest
from unittest import mock

import compiler_memory_gate
from compiler_memory_gate import (
    _build_passed,
    child_environment,
    execute,
    file_manifest,
    repository_manifest,
    reset_directory,
    run_controlled,
    run_stress_gate,
    validate_output,
)


LINUX = sys.platform == "linux" and hasattr(os, "wait4")


@unittest.skipUnless(LINUX, "RLIMIT_AS is a Linux gate")
class ControlledProcessTests(unittest.TestCase):
    def test_success_inherits_the_exact_address_space_ceiling(self):
        with tempfile.TemporaryDirectory() as directory:
            log = Path(directory) / "success.log"
            limit = 512 * 1024 * 1024
            result = run_controlled(
                [
                    sys.executable,
                    "-c",
                    "import resource; print(resource.getrlimit(resource.RLIMIT_AS)[0])",
                ],
                directory,
                child_environment(os.environ),
                log,
                5,
                limit,
            )
            self.assertEqual(result["exit_code"], 0)
            self.assertFalse(result["timed_out"])
            self.assertEqual(log.read_text(encoding="utf-8").strip(), str(limit))

    def test_log_capture_drains_after_the_retention_limit(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            emitted = b"0123456789" * 1000
            log = root / "bounded.log"
            result = run_controlled(
                [
                    sys.executable,
                    "-c",
                    f"import os; os.write(1, {emitted!r})",
                ],
                root,
                child_environment(os.environ),
                log,
                5,
                512 * 1024 * 1024,
                log_limit_bytes=127,
            )
            self.assertEqual(result["exit_code"], 0)
            self.assertEqual(result["log_bytes_total"], len(emitted))
            self.assertEqual(result["log_bytes_retained"], 127)
            self.assertTrue(result["log_truncated"])
            self.assertEqual(log.read_bytes(), emitted[:127])
            self.assertEqual(
                result["log_sha256"], hashlib.sha256(emitted[:127]).hexdigest()
            )
            self.assertEqual(
                result["log_stream_sha256"], hashlib.sha256(emitted).hexdigest()
            )

    def test_address_space_refusal_is_an_ordinary_captured_exit(self):
        with tempfile.TemporaryDirectory() as directory:
            log = Path(directory) / "limited.log"
            limit = 256 * 1024 * 1024
            program = (
                "import sys\n"
                "try:\n"
                "    bytearray(512 * 1024 * 1024)\n"
                "except MemoryError:\n"
                "    print('allocation-refused')\n"
                "    sys.exit(73)\n"
                "sys.exit(74)\n"
            )
            result = run_controlled(
                [sys.executable, "-c", program],
                directory,
                child_environment(os.environ),
                log,
                5,
                limit,
            )
            self.assertEqual(result["exit_code"], 73)
            self.assertFalse(result["timed_out"])
            self.assertEqual(log.read_text(encoding="utf-8").strip(), "allocation-refused")

    def test_timeout_kills_the_process_group_and_stops_its_descendant(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            heartbeat = root / "heartbeat"
            descendant = root / "descendant.py"
            descendant.write_text(
                "import sys, time\n"
                "with open(sys.argv[1], 'ab', buffering=0) as output:\n"
                "    while True:\n"
                "        output.write(b'x')\n"
                "        time.sleep(0.01)\n",
                encoding="utf-8",
            )
            helper = root / "helper.py"
            helper.write_text(
                "import signal, subprocess, sys, time\n"
                "child = subprocess.Popen([sys.executable, sys.argv[1], sys.argv[2]])\n"
                "print(child.pid, flush=True)\n"
                "signal.signal(signal.SIGTERM, signal.SIG_IGN)\n"
                "while True: time.sleep(1)\n",
                encoding="utf-8",
            )
            log = root / "timeout.log"
            result = run_controlled(
                [sys.executable, str(helper), str(descendant), str(heartbeat)],
                root,
                child_environment(os.environ),
                log,
                1,
                512 * 1024 * 1024,
                termination_grace_seconds=0.1,
            )
            self.assertTrue(result["timed_out"])
            self.assertTrue(result["process_group_cleanup_required"])
            self.assertTrue(result["forced_process_group_cleanup"])
            self.assertEqual(result["termination_signal"], signal.SIGKILL)
            child_pid = int(log.read_text(encoding="utf-8").strip())
            size = heartbeat.stat().st_size
            time.sleep(0.1)
            self.assertEqual(heartbeat.stat().st_size, size)
            state = Path(f"/proc/{child_pid}/stat")
            if state.exists():
                self.assertEqual(state.read_text(encoding="utf-8").split()[2], "Z")

    def test_successful_parent_does_not_leave_a_descendant_running(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            heartbeat = root / "heartbeat"
            descendant = root / "descendant.py"
            descendant.write_text(
                "import sys, time\n"
                "with open(sys.argv[1], 'ab', buffering=0) as output:\n"
                "    while True:\n"
                "        output.write(b'x')\n"
                "        time.sleep(0.01)\n",
                encoding="utf-8",
            )
            helper = root / "helper.py"
            helper.write_text(
                "import subprocess, sys, time\n"
                "subprocess.Popen([sys.executable, sys.argv[1], sys.argv[2]])\n"
                "time.sleep(0.1)\n",
                encoding="utf-8",
            )
            result = run_controlled(
                [sys.executable, str(helper), str(descendant), str(heartbeat)],
                root,
                child_environment(os.environ),
                root / "success-with-child.log",
                5,
                512 * 1024 * 1024,
                termination_grace_seconds=0.1,
            )
            self.assertEqual(result["exit_code"], 0)
            self.assertTrue(result["process_group_cleanup_required"])
            self.assertFalse(result["forced_process_group_cleanup"])
            size = heartbeat.stat().st_size
            time.sleep(0.1)
            self.assertEqual(heartbeat.stat().st_size, size)


@unittest.skipUnless(LINUX, "RLIMIT_AS is a Linux gate")
class StressGateTests(unittest.TestCase):
    def test_success_report_requires_matching_repetitions_and_expected_refusals(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            fake = root / "wzi"
            fake.write_text(
                "#!/usr/bin/env python3\n"
                "import json, pathlib, sys\n"
                "source = pathlib.Path('main.wzi').read_text()\n"
                "if '--compiler-limits' in sys.argv:\n"
                "    print(json.dumps({'error': "
                "{'code': 'compiler-budget-exceeded'}}, sort_keys=True))\n"
                "    sys.exit(1)\n"
                "if 'value600' in source:\n"
                "    print(json.dumps([{'code': 'type-size-limit'}], sort_keys=True))\n"
                "    sys.exit(1)\n"
                "print(json.dumps([], sort_keys=True))\n",
                encoding="utf-8",
            )
            fake.chmod(fake.stat().st_mode | stat.S_IXUSR)
            output = root / "evidence"
            output.mkdir()
            report = run_stress_gate(
                fake,
                output,
                512 * 1024 * 1024,
                5,
                workload_options={
                    "module_count": 2,
                    "functions_per_module": 2,
                    "growth_layers": 600,
                },
            )
            self.assertEqual(report["status"], "pass")
            self.assertEqual([case["status"] for case in report["cases"]], ["pass"] * 3)
            self.assertTrue(all(case["outputs_deterministic"] for case in report["cases"]))
            retained = json.loads((output / "execution.json").read_text(encoding="utf-8"))
            self.assertEqual(retained, report)

    def test_refusal_names_in_messages_do_not_satisfy_exact_json_codes(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            fake = root / "wzi"
            fake.write_text(
                "#!/usr/bin/env python3\n"
                "import json, pathlib, sys\n"
                "source = pathlib.Path('main.wzi').read_text()\n"
                "if '--compiler-limits' in sys.argv:\n"
                "    print(json.dumps({'error': {'code': 'wrong', "
                "'message': 'compiler-budget-exceeded'}}))\n"
                "    sys.exit(1)\n"
                "if 'value600' in source:\n"
                "    print(json.dumps([{'code': 'wrong', 'message': 'type-size-limit'}]))\n"
                "    sys.exit(1)\n"
                "print(json.dumps([]))\n",
                encoding="utf-8",
            )
            fake.chmod(fake.stat().st_mode | stat.S_IXUSR)
            output = root / "evidence"
            output.mkdir()
            report = run_stress_gate(
                fake,
                output,
                512 * 1024 * 1024,
                5,
                workload_options={
                    "module_count": 1,
                    "functions_per_module": 1,
                    "growth_layers": 600,
                },
            )
            self.assertEqual(report["status"], "fail")
            self.assertTrue(report["cases"][0]["expected_json_present"])
            self.assertFalse(report["cases"][1]["expected_json_present"])
            self.assertFalse(report["cases"][2]["expected_json_present"])

    def test_success_case_requires_the_exact_empty_diagnostics_array(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            fake = root / "wzi"
            fake.write_text(
                "#!/usr/bin/env python3\n"
                "import json, pathlib, sys\n"
                "source = pathlib.Path('main.wzi').read_text()\n"
                "if '--compiler-limits' in sys.argv:\n"
                "    print(json.dumps({'error': "
                "{'code': 'compiler-budget-exceeded'}}, sort_keys=True))\n"
                "    sys.exit(1)\n"
                "if 'value600' in source:\n"
                "    print(json.dumps([{'code': 'type-size-limit'}], sort_keys=True))\n"
                "    sys.exit(1)\n"
                "print(json.dumps({'diagnostics': []}, sort_keys=True))\n",
                encoding="utf-8",
            )
            fake.chmod(fake.stat().st_mode | stat.S_IXUSR)
            output = root / "evidence"
            output.mkdir()
            report = run_stress_gate(
                fake,
                output,
                512 * 1024 * 1024,
                5,
                workload_options={
                    "module_count": 1,
                    "functions_per_module": 1,
                    "growth_layers": 600,
                },
            )

            self.assertEqual(report["status"], "fail")
            self.assertFalse(report["cases"][0]["expected_json_present"])
            self.assertTrue(report["cases"][1]["expected_json_present"])
            self.assertTrue(report["cases"][2]["expected_json_present"])

    def test_generation_exception_leaves_a_terminal_atomic_report(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            fake = root / "wzi"
            fake.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
            fake.chmod(fake.stat().st_mode | stat.S_IXUSR)
            output = root / "evidence"
            output.mkdir()
            report = run_stress_gate(
                fake,
                output,
                256 * 1024 * 1024,
                5,
                workload_options={"unsupported": 1},
            )
            self.assertEqual(report["status"], "fail")
            self.assertEqual(report["failure"]["stage"], "generate-workloads")
            retained = json.loads(
                (output / "execution.json").read_text(encoding="utf-8")
            )
            self.assertEqual(retained, report)

    def test_any_truncated_case_log_fails_the_gate(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            fake = root / "wzi"
            fake.write_text(
                "#!/usr/bin/env python3\n"
                "import pathlib, sys\n"
                "print('x' * 4096)\n"
                "source = pathlib.Path('main.wzi').read_text()\n"
                "if '--compiler-limits' in sys.argv or 'value600' in source:\n"
                "    sys.exit(1)\n",
                encoding="utf-8",
            )
            fake.chmod(fake.stat().st_mode | stat.S_IXUSR)
            output = root / "evidence"
            output.mkdir()
            report = run_stress_gate(
                fake,
                output,
                256 * 1024 * 1024,
                5,
                workload_options={
                    "module_count": 1,
                    "functions_per_module": 1,
                    "growth_layers": 600,
                },
                log_limit_bytes=64,
            )
            self.assertEqual(report["status"], "fail")
            self.assertTrue(
                all(
                    run["log_truncated"]
                    for case in report["cases"]
                    for run in case["runs"]
                )
            )
            self.assertTrue(all(case["status"] == "fail" for case in report["cases"]))

    def test_unexpected_abnormal_exit_fails_without_losing_the_report(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            fake = root / "wzi"
            fake.write_text("#!/bin/sh\nkill -KILL $$\n", encoding="utf-8")
            fake.chmod(fake.stat().st_mode | stat.S_IXUSR)
            output = root / "evidence"
            output.mkdir()
            report = run_stress_gate(
                fake,
                output,
                256 * 1024 * 1024,
                5,
                workload_options={
                    "module_count": 1,
                    "functions_per_module": 1,
                    "growth_layers": 600,
                },
            )
            self.assertEqual(report["status"], "fail")
            self.assertTrue(all(case["status"] == "fail" for case in report["cases"]))
            self.assertTrue(
                all(
                    run["termination_signal"] == signal.SIGKILL
                    for case in report["cases"]
                    for run in case["runs"]
                )
            )
            retained = json.loads((output / "execution.json").read_text(encoding="utf-8"))
            self.assertEqual(retained, report)


@unittest.skipUnless(LINUX, "filesystem boundary is exercised on the Linux gate")
class FilesystemBoundaryTests(unittest.TestCase):
    def test_reset_is_confined_and_preserves_sibling_and_outside_sentinels(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / "repo"
            target = root / "target"
            output = target / "memory"
            output.mkdir(parents=True)
            (output / "stale").write_text("old", encoding="utf-8")
            sibling = target / "sibling"
            sibling.write_text("inside", encoding="utf-8")
            outside = Path(directory) / "outside"
            outside.write_text("outside", encoding="utf-8")

            selected = validate_output(root, output)
            reset_directory(selected, target)

            self.assertTrue(output.is_dir())
            self.assertEqual(list(output.iterdir()), [])
            self.assertEqual(sibling.read_text(encoding="utf-8"), "inside")
            self.assertEqual(outside.read_text(encoding="utf-8"), "outside")

    def test_output_rejects_outside_root_and_every_link_component(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / "repo"
            target = root / "target"
            target.mkdir(parents=True)
            outside = Path(directory) / "outside"
            outside.mkdir()
            sentinel = outside / "sentinel"
            sentinel.write_text("keep", encoding="utf-8")

            with self.assertRaises(ValueError):
                validate_output(root, outside / "evidence")
            with self.assertRaises(ValueError):
                validate_output(root, target)

            linked_parent = target / "linked-parent"
            linked_parent.symlink_to(outside, target_is_directory=True)
            with self.assertRaises(ValueError):
                validate_output(root, linked_parent / "evidence")

            linked_final = target / "linked-final"
            linked_final.symlink_to(outside, target_is_directory=True)
            with self.assertRaises(ValueError):
                validate_output(root, linked_final)
            self.assertEqual(sentinel.read_text(encoding="utf-8"), "keep")

    def test_manifest_refuses_a_link_instead_of_hashing_its_target(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / "inputs"
            root.mkdir()
            outside = Path(directory) / "outside"
            outside.write_text("secret", encoding="utf-8")
            (root / "linked").symlink_to(outside)
            with self.assertRaisesRegex(ValueError, "must not be a link"):
                file_manifest(root)

    def test_repository_manifest_binds_ignore_rules_and_newly_visible_sources(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / "repo"
            source = root / "crates" / "hidden.rs"
            source.parent.mkdir(parents=True)
            source.write_text("hidden\n", encoding="utf-8")
            ignore = root / ".gitignore"
            ignore.write_text("/crates/hidden.rs\n", encoding="utf-8")
            subprocess.run(["git", "init", "--quiet"], cwd=root, check=True)
            subprocess.run(["git", "add", ".gitignore"], cwd=root, check=True)

            hidden = repository_manifest(root)
            self.assertIn(".gitignore", hidden["files"])
            self.assertNotIn("crates/hidden.rs", hidden["files"])

            ignore.write_text("", encoding="utf-8")
            visible = repository_manifest(root)
            self.assertIn("crates/hidden.rs", visible["files"])
            self.assertNotEqual(hidden["sha256"], visible["sha256"])

    def test_repository_manifest_records_a_tracked_worktree_deletion(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / "repo"
            source = root / "crates" / "retired.rs"
            source.parent.mkdir(parents=True)
            source.write_text("retired\n", encoding="utf-8")
            subprocess.run(["git", "init", "--quiet"], cwd=root, check=True)
            subprocess.run(["git", "add", "crates/retired.rs"], cwd=root, check=True)

            present = repository_manifest(root)
            self.assertNotEqual(present["files"]["crates/retired.rs"], "missing")

            source.unlink()
            deleted = repository_manifest(root)
            self.assertEqual(deleted["files"]["crates/retired.rs"], "missing")
            self.assertNotEqual(present["sha256"], deleted["sha256"])


@unittest.skipUnless(LINUX, "RLIMIT_AS is a Linux gate")
class TerminalReportTests(unittest.TestCase):
    def test_build_pass_rejects_every_abnormal_boundary(self):
        clean = {
            "exit_code": 0,
            "timed_out": False,
            "process_group_cleanup_required": False,
            "forced_process_group_cleanup": False,
            "log_truncated": False,
            "spawn_error": None,
            "stream_error": None,
        }
        self.assertTrue(_build_passed(clean))
        for field, value in (
            ("process_group_cleanup_required", True),
            ("forced_process_group_cleanup", True),
            ("log_truncated", True),
            ("spawn_error", "missing"),
            ("stream_error", "read failed"),
        ):
            abnormal = dict(clean)
            abnormal[field] = value
            self.assertFalse(_build_passed(abnormal), field)

    def test_build_failure_records_after_sources_and_terminal_reason(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / "repo"
            root.mkdir()
            subprocess.run(["git", "init", "--quiet"], cwd=root, check=True)
            subprocess.run(
                ["git", "config", "user.email", "gate@example.invalid"],
                cwd=root,
                check=True,
            )
            subprocess.run(
                ["git", "config", "user.name", "Memory Gate"],
                cwd=root,
                check=True,
            )
            (root / "Cargo.toml").write_text("[workspace]\nmembers = []\n", encoding="utf-8")
            subprocess.run(["git", "add", "Cargo.toml"], cwd=root, check=True)
            subprocess.run(
                ["git", "commit", "--quiet", "-m", "fixture"], cwd=root, check=True
            )
            tools = root / "tools"
            tools.mkdir()
            cargo = tools / "cargo"
            cargo.write_text("#!/bin/sh\necho build-refused\nexit 7\n", encoding="utf-8")
            cargo.chmod(cargo.stat().st_mode | stat.S_IXUSR)
            rustc = tools / "rustc"
            rustc.write_text("#!/bin/sh\necho fixture-rustc\n", encoding="utf-8")
            rustc.chmod(rustc.stat().st_mode | stat.S_IXUSR)
            args = SimpleNamespace(
                output=Path("target/evidence"),
                wzi=None,
                address_space_mib=256,
                timeout_seconds=5,
                build_timeout_seconds=5,
                log_limit_bytes=1024,
            )
            environment = {"PATH": f"{tools}{os.pathsep}{os.environ['PATH']}"}
            with mock.patch.dict(os.environ, environment):
                result = execute(args, root)

            self.assertEqual(result, 1)
            output = root / "target" / "evidence"
            report = json.loads(
                (output / "execution.json").read_text(encoding="utf-8")
            )
            self.assertEqual(report["status"], "fail")
            self.assertEqual(report["build"]["status"], "fail")
            self.assertEqual(report["failure"]["stage"], "build-compiler")
            self.assertEqual(report["provenance"]["status"], "stable")
            self.assertEqual(
                report["provenance"]["sources_before_build_sha256"],
                report["provenance"]["sources_after_build_sha256"],
            )
            self.assertEqual(
                report["provenance"]["sources_before_build_sha256"],
                report["provenance"]["sources_after_run_sha256"],
            )

    def test_final_source_snapshot_failure_cannot_leave_a_passing_report(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / "repo"
            root.mkdir()
            subprocess.run(["git", "init", "--quiet"], cwd=root, check=True)
            subprocess.run(
                ["git", "config", "user.email", "gate@example.invalid"],
                cwd=root,
                check=True,
            )
            subprocess.run(
                ["git", "config", "user.name", "Memory Gate"],
                cwd=root,
                check=True,
            )
            (root / "Cargo.toml").write_text(
                "[workspace]\nmembers = []\n", encoding="utf-8"
            )
            subprocess.run(["git", "add", "Cargo.toml"], cwd=root, check=True)
            subprocess.run(
                ["git", "commit", "--quiet", "-m", "fixture"], cwd=root, check=True
            )
            wzi = root / "wzi"
            wzi.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
            wzi.chmod(wzi.stat().st_mode | stat.S_IXUSR)
            tools = root / "tools"
            tools.mkdir()
            rustc = tools / "rustc"
            rustc.write_text("#!/bin/sh\necho fixture-rustc\n", encoding="utf-8")
            rustc.chmod(rustc.stat().st_mode | stat.S_IXUSR)
            args = SimpleNamespace(
                output=Path("target/evidence"),
                wzi=wzi,
                address_space_mib=256,
                timeout_seconds=5,
                build_timeout_seconds=5,
                log_limit_bytes=1024,
            )

            original_snapshot = compiler_memory_gate._record_source_snapshot

            def record_except_final(report, root, output, key, filename):
                if key == "sources_after_run":
                    report["provenance"]["sources_after_run_error"] = "injected failure"
                    return None
                return original_snapshot(report, root, output, key, filename)

            def pass_without_running(*args, report, **kwargs):
                report["status"] = "pass"
                return report

            environment = {"PATH": f"{tools}{os.pathsep}{os.environ['PATH']}"}
            with (
                mock.patch.dict(os.environ, environment),
                mock.patch.object(
                    compiler_memory_gate,
                    "_record_source_snapshot",
                    side_effect=record_except_final,
                ),
                mock.patch.object(
                    compiler_memory_gate,
                    "run_stress_gate",
                    side_effect=pass_without_running,
                ),
            ):
                result = execute(args, root)

            self.assertEqual(result, 1)
            report = json.loads(
                (root / "target" / "evidence" / "execution.json").read_text(
                    encoding="utf-8"
                )
            )
            self.assertEqual(report["status"], "fail")
            self.assertEqual(report["provenance"]["status"], "unknown")
            self.assertEqual(
                report["failure"],
                {
                    "stage": "source-stability",
                    "reason": "too few source manifests proved stability",
                },
            )
            self.assertEqual(
                report["provenance"]["sources_after_run_error"], "injected failure"
            )


if __name__ == "__main__":
    unittest.main()
