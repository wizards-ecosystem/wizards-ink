"""WZAUDIT: protocol, evidence, checkpoint and reconciliation regressions."""
import copy
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import bench
import build_manifest
import evidence
import run_suite


def result(stdout="", exit=0, **changes):
    return dict({"exit": exit, "stdout": stdout, "stderr": "", "seconds": 0.01,
                 "timeout": False, "error": None, "panic": False}, **changes)


def tests(*rows):
    return json.dumps([dict(test=name, passed=passed, output=output, report=None if passed else {"message": "failed"}) for name, passed, output in rows])


class ProtocolTests(unittest.TestCase):
    def test_duplicate_test_names_retain_both_results_and_order(self):
        rows = run_suite.parse_tests(result(tests(("same", True, "first"), ("same", False, "second"))))
        self.assertEqual(len(rows), 2)
        self.assertEqual([row["passed"] for row in rows], [True, False])
        self.assertEqual(rows[1]["output"], "second")

    def test_json_requires_one_strict_array(self):
        for text in ('prefix []', '[] trailing', '{}', '[1]', '[{"test":"a","test":"b"}]', '[{"n":NaN}]'):
            with self.subTest(text=text), self.assertRaises(ValueError):
                run_suite.parse_json_array(result(text))

    def test_test_rows_reject_truthy_strings_missing_output_and_contradictory_reports(self):
        for row in ({"test": "a", "passed": "false"}, {"test": "a", "passed": True},
                    {"test": "a", "passed": False, "output": "", "report": None}):
            with self.subTest(row=row), self.assertRaises(ValueError):
                run_suite.parse_tests(result(json.dumps([row])))

    def examine(self, replies, expectation=None):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "case.wzi"
            path.write_text('test "a" {}', encoding="utf-8")
            with patch.object(run_suite, "run", side_effect=replies) as runner:
                record = run_suite.examine("wzi", path, 1, expectation)
                return record, runner.call_count

    def test_output_only_difference_is_a_divergence(self):
        record, calls = self.examine([result(), result("[]"), result(tests(("same", True, "one"))), result(tests(("same", True, "two")))])
        self.assertEqual(calls, 4)
        self.assertEqual(record["outcome"], "backend-divergence")
        self.assertIn("one", record["steps"]["test_vm"]["stdout"])

    def test_failure_reports_are_part_of_backend_comparison(self):
        vm = tests(("a", False, ""))
        tw = vm.replace("failed", "different failure")
        record, _ = self.examine([result(), result("[]"), result(vm, 1), result(tw, 1)])
        self.assertEqual(record["outcome"], "backend-divergence")

    def test_no_test_rows_is_never_a_pass(self):
        record, _ = self.examine([result(), result("[]"), result("[]"), result("[]")])
        self.assertEqual(record["outcome"], "no-tests")

    def test_expected_diagnostic_does_not_execute_an_invalid_program(self):
        diagnostic = [{"code": "unknown-name", "severity": "error", "message": "no such name", "labels": [{"message": "detail"}]}]
        expectation = {"kind": "check-rejected", "codes": ["unknown-name"], "fmt": "observe"}
        record, calls = self.examine([result("formatter refuses syntax", 1), result(json.dumps(diagnostic), 1)], expectation)
        self.assertEqual(calls, 2)
        self.assertEqual(record["outcome"], "expected-rejection")
        self.assertEqual(record["steps"]["check"]["parsed"], diagnostic)

    def test_unclassified_probe_is_inventory_only(self):
        record, calls = self.examine([], {"kind": "manual-review"})
        self.assertEqual(calls, 0)
        self.assertEqual(record["outcome"], "manual-review")

    def test_changed_sources_and_changed_expectations_are_not_reusable(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "case.wzi"
            path.write_text("one", encoding="utf-8")
            record = {"outcome": "pass", "source_stable": True, "source_sha256": evidence.sha256(path), "expectation": run_suite.PASS}
            self.assertTrue(run_suite.reusable(record, path, run_suite.PASS))
            self.assertFalse(run_suite.reusable(record, path, {"kind": "manual-review"}))
            path.write_text("two", encoding="utf-8")
            self.assertFalse(run_suite.reusable(record, path, run_suite.PASS))


class ProcessTests(unittest.TestCase):
    def test_build_provenance_pins_cargos_actual_artifact(self):
        with tempfile.TemporaryDirectory() as directory:
            default = Path(directory) / "default-wzi"
            artifact = Path(directory) / "artifact-wzi"
            artifact.write_text("built binary", encoding="utf-8")

            def invoke(command, timeout):
                if command[:2] == ["cargo", "build"]:
                    return result(json.dumps({"reason": "compiler-artifact", "target": {"name": "wzi"}, "executable": str(artifact)}))
                return result("version")

            with patch.object(evidence, "DEFAULT_WZI", default), patch.object(evidence, "compiler_identity", return_value={"sha256": "compiler"}), patch.object(evidence, "run", side_effect=invoke):
                identity = evidence.provenance(default, build=True)
            self.assertEqual(identity["binary"]["sha256"], evidence.sha256(artifact))
            self.assertEqual(Path(identity["binary"]["path"]), artifact)
            self.assertEqual(identity["source_binding"], "built-from-recorded-inputs")

    def test_source_changes_prevent_a_build_attestation(self):
        with tempfile.TemporaryDirectory() as directory:
            binary = Path(directory) / "wzi"
            binary.write_text("binary", encoding="utf-8")
            with patch.object(evidence, "compiler_identity", side_effect=[{"sha256": "before"}, {"sha256": "after"}]), patch.object(evidence, "run", return_value=result("version")):
                with self.assertRaises(ValueError):
                    evidence.provenance(binary)

    def test_timeout_keeps_partial_stdout_stderr_and_command(self):
        failure = subprocess.TimeoutExpired(["fake"], 1, output=b"partial", stderr=b"detail")
        with patch.object(evidence.subprocess, "run", side_effect=failure):
            row = evidence.run(["fake"], 1)
        self.assertTrue(row["timeout"])
        self.assertEqual(row["stdout"], "partial")
        self.assertEqual(row["stderr"], "detail")
        self.assertEqual(row["command"], ["fake"])

    def test_process_start_failure_is_evidence(self):
        with patch.object(evidence.subprocess, "run", side_effect=FileNotFoundError("missing")):
            row = evidence.run(["fake"], 1)
        self.assertEqual(row["error"], "missing")
        self.assertFalse(evidence.successful(row))

    def test_real_process_preserves_unicode_and_large_outputs(self):
        row = evidence.run([sys.executable, "-c", "import sys; sys.stdout.buffer.write(('snowman \\u2603' * 1000).encode()); sys.stderr.write('detail')"], 10)
        self.assertTrue(evidence.successful(row))
        self.assertEqual(row["stdout"], "snowman \u2603" * 1000)
        self.assertEqual(row["stderr"], "detail")


class ResumeTests(unittest.TestCase):
    def test_interrupted_checkpoint_resumes_only_finished_matching_cases(self):
        with tempfile.TemporaryDirectory() as directory:
            suite = Path(directory)
            (suite / "problems").mkdir()
            binary = suite / "fake-wzi"
            binary.write_text("binary", encoding="utf-8")
            paths = [suite / "problems" / name for name in ("a.wzi", "b.wzi")]
            for path in paths:
                path.write_text('test "a" {}', encoding="utf-8")
            identity = {"binary": {"path": str(binary), "sha256": evidence.sha256(binary)}, "compiler_inputs": {"sha256": "compiler"}, "source_binding": "unattested"}

            def finished(wzi, path, timeout, expectation):
                return {"file": path.name, "dir": "problems", "source_sha256": evidence.sha256(path), "source_stable": True,
                        "expectation": expectation, "outcome": "pass", "test_count": 1}

            first = suite / "first.json"
            second = suite / "second.json"
            with patch.object(run_suite, "SUITE", suite), patch.object(run_suite, "provenance", return_value=identity), \
                 patch.object(run_suite, "compiler_identity", return_value={"sha256": "compiler"}), \
                 patch.object(run_suite, "tree_identity", return_value={"sha256": "harness"}), \
                 patch("builtins.print"):
                completed = finished(str(binary), paths[0], 60, run_suite.PASS)
                with patch.object(run_suite, "examine", side_effect=[completed, KeyboardInterrupt]):
                    with self.assertRaises(KeyboardInterrupt):
                        run_suite.main(["--output", str(first)])
                checkpoint = json.loads(first.read_text(encoding="utf-8"))
                self.assertFalse(checkpoint["complete"])
                self.assertEqual(len(checkpoint["records"]), 1)
                with patch.object(run_suite, "examine", side_effect=finished) as examine:
                    self.assertEqual(run_suite.main(["--resume", str(first), "--output", str(second)]), 0)
                    self.assertEqual(examine.call_count, 1)
                resumed = json.loads(second.read_text(encoding="utf-8"))
                self.assertTrue(resumed["complete"])
                self.assertEqual(resumed["records"][0]["reused_from"], str(first))


class BenchmarkTests(unittest.TestCase):
    def test_protocol_rejects_duplicate_malformed_and_negative_metrics(self):
        for text in ("bench x seq_ms=1 seq_ms=2 conc_ms=3 same=true", "bench x seq_ms=-1 conc_ms=2 same=true",
                     "bench x seq_ms=1 conc_ms=2 same=yes", "bench x seq_ms=1 conc_ms=2 same=true\nbench y seq_ms=2 conc_ms=3 same=true"):
            with self.subTest(text=text), self.assertRaises(ValueError):
                bench.parse_bench(text)

    def measure(self, replies):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "case.wzi"
            path.write_text("benchmark", encoding="utf-8")
            with patch.object(bench, "run", side_effect=replies):
                return bench.bench("wzi", path, len(replies), 1, warmups=0)

    def test_failed_attempt_cannot_be_hidden_by_successful_samples(self):
        row = self.measure([result("bench x seq_ms=10 conc_ms=20 same=true"), result("", 1)])
        self.assertEqual(row["outcome"], "invalid-samples")
        self.assertNotIn("paired_overhead", row)

    def test_ratios_are_paired_before_aggregation(self):
        row = self.measure([result("bench x seq_ms=1 conc_ms=10 same=true"), result("bench x seq_ms=10 conc_ms=1 same=true")])
        self.assertEqual(row["paired_overhead"]["samples"], [10, 0.1])
        self.assertEqual(row["paired_overhead"]["median"], 5.05)

    def test_sub_resolution_timings_do_not_claim_an_overhead(self):
        row = self.measure([result("bench x seq_ms=0 conc_ms=1 same=true")])
        self.assertEqual(row["outcome"], "timer-resolution")

    def test_reported_exit_field_cannot_override_process_failure(self):
        row = self.measure([result("bench x seq_ms=1 conc_ms=2 same=true exit=0", 1)])
        self.assertEqual(row["outcome"], "invalid-samples")


class ReconciliationTests(unittest.TestCase):
    def test_all_catalog_rows_and_all_stage_returns_survive(self):
        catalog = [{"id": 1, "slug": "one"}, {"id": 2, "slug": "two"}]
        rows = [{"file": "lc0001_one.wzi", "stage": "author", "result": {"status": "pass"}},
                {"file": "lc0001_one.wzi", "stage": "verify", "result": {"verdict": "reviewed"}},
                {"file": "lc0001_one.wzi", "stage": "author", "result": {"status": "partial"}}]
        original = copy.deepcopy(rows)
        with tempfile.TemporaryDirectory() as directory:
            (Path(directory) / "lc0001_one.wzi").write_text("one", encoding="utf-8")
            entries = build_manifest.build_entries(rows, catalog, directory)
        self.assertEqual(len(entries), 2)
        self.assertEqual(len(entries[0]["authoring"]["records"]), 3)
        self.assertEqual(entries[0]["authoring"]["reported_status"], "partial")
        self.assertEqual(entries[0]["verification"]["status"], "not-run")
        self.assertFalse(entries[1]["present"])
        self.assertEqual(rows, original)

    def test_duplicate_problem_ids_are_rejected(self):
        with tempfile.TemporaryDirectory() as directory:
            for name in ("lc0001_one.wzi", "lc0001_another.wzi"):
                (Path(directory) / name).write_text("case", encoding="utf-8")
            with self.assertRaises(ValueError):
                build_manifest.build_entries([], [], directory)

    def test_current_verification_requires_current_compiler_and_matching_source(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "lc0001_one.wzi"
            path.write_text("source", encoding="utf-8")
            row = {"current_compiler": False, "timeout_seconds": 120, "record": {"dir": "problems", "file": path.name, "outcome": "pass", "source_stable": True, "source_sha256": evidence.sha256(path)}}
            entries = build_manifest.build_entries([], [{"id": 1, "slug": "one"}], directory, observations=[row])
            self.assertEqual(entries[0]["verification"]["status"], "not-run")
            row["current_compiler"] = True
            entries = build_manifest.build_entries([], [{"id": 1, "slug": "one"}], directory, observations=[row])
            self.assertEqual(entries[0]["verification"]["status"], "pass")
            path.write_text("changed", encoding="utf-8")
            entries = build_manifest.build_entries([], [{"id": 1, "slug": "one"}], directory, observations=[row])
            self.assertEqual(entries[0]["verification"]["status"], "not-run")


if __name__ == "__main__":
    unittest.main()
