"""WZAUDIT: independent numeric expectations and actual runner boundaries."""

import copy
from contextlib import ExitStack
from functools import lru_cache
import io
from itertools import product
import json
import math
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

import compare_arrays as comparison
import numeric_sequence_oracles as oracle
import retained
from retained import needs_retained


def interval_products(values):
    answer = []
    for start in range(len(values)):
        total = 1
        for value in values[start:]:
            total *= value
            answer.append(total)
    return answer


def exhaustive_answer(problem, values, parameter):
    n = len(values)
    if problem == 33:
        return next((i for i, value in enumerate(values) if value == parameter), None)
    if problem == 42:
        return sum(min(max(values[:i + 1]), max(values[i:])) - value for i, value in enumerate(values))
    if problem in (45, 55):
        @lru_cache(None)
        def steps(at):
            if at == n - 1:
                return 0
            return min((1 + steps(next_at) for next_at in range(at + 1, min(n, at + values[at] + 1))), default=math.inf)
        result = steps(0)
        return int(result != math.inf) if problem == 55 else result
    if problem == 53:
        return max(sum(values[a:b]) for a in range(n) for b in range(a + 1, n + 1))
    if problem == 70:
        @lru_cache(None)
        def paths(left):
            return int(left == 0) if left <= 0 else paths(left - 1) + paths(left - 2)
        return paths(parameter)
    if problem == 121:
        return max([0] + [values[b] - values[a] for a in range(n) for b in range(a + 1, n)])
    if problem == 152:
        return max(interval_products(values))
    if problem == 153:
        return min(values)
    if problem in (198, 213, 300):
        answers = []
        for mask in range(1 << n):
            selected = [i for i in range(n) if mask & (1 << i)]
            if problem == 300:
                if all(values[a] < values[b] for a, b in zip(selected, selected[1:])):
                    answers.append(len(selected))
            elif not any(b == a + 1 for a, b in zip(selected, selected[1:])) and not (
                    problem == 213 and n > 1 and 0 in selected and n - 1 in selected):
                answers.append(sum(values[i] for i in selected))
        return max(answers)
    if problem == 268:
        return next(value for value in range(n + 1) if values.count(value) == 0)
    if problem == 322:
        @lru_cache(None)
        def count(left):
            return 0 if left == 0 else min((1 + count(left - value) for value in values if value <= left), default=math.inf)
        result = count(parameter)
        return None if result == math.inf else result
    if problem == 739:
        return [next((j - i for j in range(i + 1, n) if values[j] > value), 0) for i, value in enumerate(values)]
    if problem == 746:
        @lru_cache(None)
        def path(at):
            return 0 if at >= n else values[at] + min(path(at + 1), path(at + 2))
        return min(path(0), path(1))
    if problem == 875:
        return next(speed for speed in range(1, max(values) + 1) if sum(math.ceil(value / speed) for value in values) <= parameter)
    raise AssertionError(problem)


class NumericOracles(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if retained.PRESENT:
            cls.contract, cls.selected = comparison.inventory("numeric-sequences")
            cls.document = json.loads((comparison.NUMERIC_SEQUENCES / "cases.json").read_text(encoding="utf-8"))

    @needs_retained
    def test_every_generated_domain_matches_independent_enumeration(self):
        checked = set()
        for row in self.selected:
            if row["name"].startswith("small-"):
                got = oracle.expected(row["problem"], row["numbers"], row["parameter"])
                want = exhaustive_answer(row["problem"], row["numbers"], row["parameter"])
                self.assertEqual(got, want, row["name"])
                checked.add(row["problem"])
        self.assertEqual(checked, set(oracle.IDS))

    @needs_retained
    def test_source_helpers_and_original_history_are_exactly_preserved(self):
        bindings = comparison.check_drivers(self.contract, "numeric-sequences")
        self.assertEqual(len(bindings), 69)
        self.assertEqual(sum(1 + len(row["helpers"]) for row in self.contract["problems"]), 19)
        self.assertEqual(self.contract["denominator"], 150)
        for problem in (213, 875):
            row = next(x for x in self.contract["problems"] if x["id"] == problem)
            current = (comparison.NUMERIC_SEQUENCES / row["directory"] / "main.wzi").read_text(encoding="utf-8")
            changed = current.replace("fn " + row["helpers"][0]["name"], "fn changed_helper", 1)
            with patch.object(Path, "read_bytes", return_value=changed.encode()):
                with self.assertRaisesRegex(ValueError, "declaration"):
                    comparison.check_drivers({"problems": [row]}, "numeric-sequences")

    @needs_retained
    def test_actual_inventory_keeps_original_maxima_and_bounded_native_population(self):
        for problem in oracle.IDS:
            original = [x for x in self.selected if x["problem"] == problem and x["domain"] == "original"]
            self.assertTrue(any(x["parameter"] == 45 if problem == 70 else len(x["numbers"]) == oracle.BOUNDS[problem][1] for x in original))
        self.assertTrue(any(x["problem"] == 322 and x["parameter"] == 10000 and len(x["numbers"]) == 12 for x in self.selected))
        native = [x for x in self.selected if x["native_diagnostic"]]
        self.assertEqual({x["problem"] for x in native}, set(oracle.IDS))
        self.assertEqual(len(native), 17)
        self.assertTrue(all(x["domain"] == "original" and len(x["numbers"]) <= 32 for x in native))

    def test_signed32_product_promise_matches_every_interval(self):
        samples = [list(values) for length in range(1, 6) for values in product((-2, -1, 0, 1, 2), repeat=length)]
        samples.extend(([-2] + [2] * 30, [-1] + [2] * 31, [2] * 31 + [-1], [-2] + [2] * 30 + [-1],
                        [0, -2, *([2] * 30), 0], [10] * 10, [-1, -1, -2, *([2] * 30)]))
        accepted = refused = 0
        for values in samples:
            valid = all(-(2**31) <= value < 2**31 for value in interval_products(values))
            try:
                oracle.validate_product_promise(values)
            except ValueError:
                refused += 1
                self.assertFalse(valid, values)
            else:
                accepted += 1
                self.assertTrue(valid, values)
        self.assertGreater(accepted, 0)
        self.assertGreater(refused, 0)

    def test_entire_maximum_temperature_output_and_late_difference(self):
        values = [30] * 99999 + [100]
        answer = list(range(99999, 0, -1)) + [0]
        oracle.validate_output(739, values, 0, answer)
        for bad in (answer[:-1], answer + [0], answer[:-1] + [1]):
            with self.assertRaises(ValueError):
                oracle.validate_output(739, values, 0, bad)

    def test_scalar_stairs_and_wide_banana_sums(self):
        oracle.validate_input(70, [], 45)
        oracle.validate_output(70, [], 45, [1836311903])
        for values, parameter in (([0], 45), ([], 0), ([], 46), ([], True)):
            with self.assertRaises(ValueError):
                oracle.validate_input(70, values, parameter)
        values = [10**9] * 10000
        self.assertEqual(sum(values), 10**13)
        oracle.validate_output(875, values, 10**9, [10000])
        for bad in ([9999], [10001], None):
            with self.assertRaises(ValueError):
                oracle.validate_output(875, values, 10**9, bad)

    def test_metamorphic_scan_search_dp_controls(self):
        for problem, values, transform, expected in (
                (42, [3, 0, 2, 0, 4], lambda x: list(reversed(x)), 7),
                (53, [-2, 3, -1, 4, -6], lambda x: [value * 2 for value in x], 12),
                (121, [7, 1, 5, 3, 6, 4], lambda x: [value + 20 for value in x], 5),
                (198, [2, 7, 9, 3, 1], lambda x: list(reversed(x)), 12),
                (213, [2, 7, 9, 3, 1], lambda x: x[2:] + x[:2], 11),
                (300, [3, 1, 2, 2, 4], lambda x: [value + 7 for value in x], 3)):
            oracle.validate_output(problem, transform(values), 0, [expected])
            with self.assertRaises(ValueError):
                oracle.validate_output(problem, transform(values), 0, [expected + 1])

    def test_boolean_wire_is_exact_scalar_zero_or_one(self):
        row = {"problem": 55, "numbers": [2, 0, 0], "parameter": 0, "analytic": None, "domain": "original", "name": "reachable"}
        self.assertEqual(comparison.assess([row], "R 1\n", "numeric-sequences")["rows"], 1)
        for text in ("R 0\n", "R\n", "R none\n", "R true\n", "R 01\n", "R 1 0\n", "R -0\n", "R 1\nR 1\n", ""):
            with self.assertRaises(ValueError):
                comparison.assess([row], text, "numeric-sequences")
        row["numbers"] = [0, 1]
        comparison.assess([row], "R 0\n", "numeric-sequences")
        with self.assertRaises(ValueError):
            comparison.assess([row], "R -0\n", "numeric-sequences")

    @needs_retained
    def test_strict_case_shapes_domains_and_native_selection(self):
        changes = (lambda x: x.update(schema=True), lambda x: x.update(family="arrays"),
                   lambda x: x.update(ignored=True), lambda x: x["small_domains"].pop(),
                   lambda x: x["small_domains"][0].update(values=[[1]]),
                   lambda x: x["small_domains"][0].update(values=[True]),
                   lambda x: x["cases"][0].update(problem=True),
                   lambda x: x["cases"][0].update(analytic={"answer": 0}),
                   lambda x: x["native_diagnostics"].pop(),
                   lambda x: x["native_diagnostics"].append(x["native_diagnostics"][0]))
        for change in changes:
            bad = copy.deepcopy(self.document)
            change(bad)
            with self.assertRaises(ValueError):
                oracle.cases(bad)
        for problem, values, parameter in ((33, [2, 1, 3], 0), (45, [0, 1], 0), (268, [1, 1], 0),
                                          (152, [10] * 10, 0), (875, [1, 2, 3], 2), (322, [0], 7)):
            with self.assertRaises(ValueError):
                oracle.validate_input(problem, values, parameter)

    def test_extensions_are_explicit_and_original_refusal_is_preserved(self):
        for problem, values, parameter in ((33, [], 0), (42, [], 0), (322, [1, 3], -1), (875, [3, 6, 7], 2)):
            oracle.validate_input(problem, values, parameter, original=False)
            with self.assertRaises(ValueError):
                oracle.validate_input(problem, values, parameter)
        with self.assertRaises(ValueError):
            oracle.validate_input(53, [1], 0, original=False)


class RunnerBoundaries(unittest.TestCase):
    def build_completion_control(self, final_inputs, platform=sys.platform):
        tool = {"path": sys.executable, "sha256": comparison.sha256(sys.executable), "version": {}}
        process = {"exit": 0, "timeout": False, "error": None, "panic": False,
                   "stdout": '{"GOARCH":"amd64"}', "stderr": "", "seconds": 0.0}
        with tempfile.TemporaryDirectory() as directory, ExitStack() as patches:
            root = Path(directory)
            observer = root / "arrays" / "observer"
            (observer / "src").mkdir(parents=True)
            for name in ("Cargo.toml", "Cargo.lock", "src/main.rs"):
                (observer / name).write_text("synthetic build control", encoding="utf-8")
            def dispatch(command, timeout):
                if "build" in command:
                    binary = root / "target" / "release" / ("wizzy-array-observer.exe" if platform == "win32" else "wizzy-array-observer")
                    binary.parent.mkdir(parents=True, exist_ok=True)
                    binary.write_bytes(b"synthetic binary; no compiler invoked")
                return dict(process)
            patches.enter_context(patch.dict(os.environ, {}, clear=True))
            patches.enter_context(patch.object(sys, "platform", platform))
            patches.enter_context(patch.object(comparison, "REPO", root))
            patches.enter_context(patch.object(comparison, "SUITE", root))
            patches.enter_context(patch.object(comparison, "ARRAYS", root / "arrays"))
            patches.enter_context(patch.object(comparison, "load_contract", return_value={"problems": []}))
            patches.enter_context(patch.object(comparison, "check_drivers", return_value={}))
            patches.enter_context(patch.object(comparison, "input_bindings", side_effect=[{"initial": "same"}, final_inputs]))
            patches.enter_context(patch.object(comparison, "compiler_identity", return_value={}))
            patches.enter_context(patch.object(comparison, "rust_tool", return_value=tool))
            patches.enter_context(patch.object(comparison, "tool_identity", return_value=tool))
            invoked = patches.enter_context(patch.object(comparison, "run", side_effect=dispatch))
            output = root / "build.json"
            error = None
            try:
                comparison.build_drivers(output, 10, family="numeric-sequences")
            except ValueError as failure:
                error = failure
            return json.loads(output.read_text()), error, invoked.call_count

    def test_build_completion_rejects_new_input_identity(self):
        record, error, calls = self.build_completion_control({"initial": "same", "new-review": "added"})
        self.assertIsInstance(error, ValueError)
        self.assertIn("inputs changed", str(error))
        self.assertFalse(record["comparison_inputs_stable"])
        self.assertEqual(calls, 2)

    def test_build_completion_accepts_exact_same_input_map(self):
        record, error, calls = self.build_completion_control({"initial": "same"})
        self.assertIsNone(error)
        self.assertTrue(record["comparison_inputs_stable"])
        self.assertEqual(calls, 2)

    def test_observer_binary_takes_the_cargo_name_of_each_platform(self):
        for platform, name in (("win32", "wizzy-array-observer.exe"), ("linux", "wizzy-array-observer")):
            with self.subTest(platform=platform):
                record, error, _ = self.build_completion_control({"initial": "same"}, platform)
                self.assertIsNone(error)
                observer = next(row for row in record["builds"] if row["name"] == "wizzy-observe")
                self.assertEqual(Path(observer["binary"]).name, name)
                self.assertTrue(observer["pass"])

    @needs_retained
    def test_matrix_family_keeps_numeric_inputs_and_native_boundary(self):
        comparison.family_oracle("matrix-numeric-algorithms")
        contract, selected = comparison.inventory("numeric-sequences")
        self.assertEqual({row["id"] for row in contract["problems"]}, set(oracle.IDS))
        self.assertEqual(sum(row["native_diagnostic"] for row in selected), 17)
        bindings = comparison.input_bindings("numeric-sequences")
        self.assertIn("evals/leetcode/harness/numeric_sequence_oracles.py", bindings)
        self.assertNotIn("evals/leetcode/harness/matrix_numeric_oracles.py", bindings)
        self.assertEqual(comparison.family_directory("arrays"), comparison.ARRAYS)

    @needs_retained
    def test_text_family_does_not_replace_numeric_inventory_or_diagnostic_population(self):
        comparison.family_oracle("text-algorithms")
        contract, selected = comparison.inventory("numeric-sequences")
        self.assertEqual({row["id"] for row in contract["problems"]}, set(oracle.IDS))
        self.assertEqual(sum(row["native_diagnostic"] for row in selected), 17)
        self.assertTrue(all(row["problem"] in oracle.IDS for row in selected))
        bindings = comparison.input_bindings("numeric-sequences")
        self.assertIn("evals/leetcode/harness/numeric_sequence_oracles.py", bindings)
        self.assertNotIn("evals/leetcode/harness/text_algorithm_oracles.py", bindings)

    def continuation_control(self, mutate):
        tool = {"path": sys.executable, "sha256": comparison.sha256(sys.executable), "version": {}}
        process = {"exit": 0, "timeout": False, "error": None, "panic": False, "stdout": '{"GOARCH":"amd64"}'}
        environment = dict.fromkeys(("RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "RUSTC_WRAPPER", "CARGO_BUILD_TARGET", "GOFLAGS"))
        record = {"tag": "WZAUDIT", "schema": 1, "family": "numeric-sequences", "complete": False,
                  "tools": dict.fromkeys(("rustc", "cargo", "go", "python"), tool),
                  "source_bindings": {}, "input_bindings": {}, "compiler_inputs": {},
                  "build_environment": dict(environment, CARGO_BUILD_JOBS="1", RUSTC=sys.executable, GO111MODULE="off", GOWORK="off"),
                  "go_environment": process, "builds": []}
        mutate(record)
        with tempfile.TemporaryDirectory() as directory, ExitStack() as patches:
            prior = Path(directory) / "prior.json"
            prior.write_text(json.dumps(record))
            patches.enter_context(patch.dict(os.environ, {}, clear=True))
            patches.enter_context(patch.object(comparison, "load_contract", return_value={"problems": []}))
            patches.enter_context(patch.object(comparison, "check_drivers", return_value={}))
            patches.enter_context(patch.object(comparison, "input_bindings", return_value={}))
            patches.enter_context(patch.object(comparison, "compiler_identity", return_value={}))
            patches.enter_context(patch.object(comparison, "rust_tool", return_value=tool))
            patches.enter_context(patch.object(comparison, "tool_identity", return_value=tool))
            invoked = patches.enter_context(patch.object(comparison, "run", side_effect=[process, AssertionError("valid recipe reaches build dispatch")]))
            try:
                comparison.build_drivers(Path(directory) / "output.json", 10, prior, "numeric-sequences")
            except (ValueError, AssertionError) as error:
                return error, invoked.call_count
        raise AssertionError("control must stop before real compilation")

    def test_continuation_rejects_unknown_top_level_and_build_row_fields(self):
        error, calls = self.continuation_control(lambda record: record.update(ignored_future_option=True))
        self.assertIsInstance(error, ValueError)
        self.assertIn("expected exactly", str(error))
        self.assertEqual(calls, 1)
        row = {"name": "wizzy-observe", "process": {}, "sources": {}, "profile": "optimized",
               "binary": "unexecuted", "binary_sha256": "unexecuted", "source_stable": True, "pass": True, "ignored": True}
        error, calls = self.continuation_control(lambda record: record.update(builds=[row]))
        self.assertIsInstance(error, ValueError)
        self.assertIn("continued build row", str(error))
        self.assertEqual(calls, 1)

    def test_continuation_rejects_changed_go_target_before_build_dispatch(self):
        error, calls = self.continuation_control(lambda record: record.update(go_environment=dict(record["go_environment"], stdout='{"GOARCH":"arm64"}')))
        self.assertIsInstance(error, ValueError)
        self.assertIn("Go target changed", str(error))
        self.assertEqual(calls, 1)

    def test_continuation_accepts_same_target_and_consumes_valid_recipe(self):
        error, calls = self.continuation_control(lambda record: None)
        self.assertIsInstance(error, AssertionError)
        self.assertEqual(str(error), "valid recipe reaches build dispatch")
        self.assertEqual(calls, 2)

    def measured_control(self, directory, family, failure=None):
        problem = 55 if family == "numeric-sequences" else 217
        chosen = [{"problem": problem, "numbers": [2, 0, 0] if problem == 55 else [1, 1],
                   "parameter": 0, "analytic": None, "domain": "original", "name": "control",
                   "native_diagnostic": True}]
        contract = {"denominator": 150, "problems": [{"id": problem, "directory": "control",
                    "original_domain": "bounded control", "source_time": "O(n)", "source_auxiliary_storage": "O(1)"}]}
        binary = {"path": sys.executable, "sha256": comparison.sha256(sys.executable)}
        builds = {"tools": {"python": binary}, "builds": [{"name": name, "binary": binary["path"], "binary_sha256": binary["sha256"]}
                  for name in (f"{problem}-go", f"{problem}-rust-timing", f"{problem}-rust-observe", "wizzy-observe")]}
        successful = {"exit": 0, "timeout": False, "error": None, "panic": False, "stdout": "R 1\n", "stderr": "", "seconds": 0.1}
        receipt = directory / "wzi.json"
        receipt.write_text(json.dumps({"source_binding": "built-from-recorded-inputs", "build": successful,
                                       "compiler_inputs": {}, "binary": binary}))
        build_receipt = directory / "build.json"
        build_receipt.write_text("{}")
        record = directory / "result.json"
        observed = []

        def process(command, timeout):
            observed.append([str(part) for part in command])
            result = dict(successful)
            if len(observed) == 1 and failure in ("wrong", "timeout", "panic"):
                result.update(stdout="R 0\n" if failure == "wrong" else "R 1\n",
                              timeout=failure == "timeout", panic=failure == "panic", stderr=failure)
                return result
            if str(command[-1]) == "native":
                result.update(exit=2, stdout="partial native diagnostic", stderr="refused native control")
            elif str(command[-1]) == "vm":
                result["stdout"] = "observer-control"
            elif str(command[-1]) == "--observe":
                if "main.py" in str(command[1]):
                    metrics = {"current_tracked_bytes": 0, "peak_tracked_bytes": 0}
                elif "rust-observe" in str(command[0]):
                    metrics = {"allocations": 0, "deallocations": 0, "reallocations": 0, "requested_bytes": 0, "freed_bytes": 0}
                else:
                    metrics = {"mallocs": 0, "frees": 0, "total_alloc_bytes": 0, "heap_alloc_before": 0, "heap_alloc_after": 0}
                result["stderr"] = json.dumps(dict(metrics, case=0, boundary="solver after input construction"))
            return result

        with ExitStack() as patches:
            patches.enter_context(patch.object(comparison, "inventory", return_value=(contract, chosen)))
            patches.enter_context(patch.object(comparison, "load_builds", return_value=builds))
            patches.enter_context(patch.object(comparison, "check_drivers", return_value={}))
            patches.enter_context(patch.object(comparison, "input_bindings", return_value={}))
            patches.enter_context(patch.object(comparison, "compiler_identity", return_value={}))
            patches.enter_context(patch.object(comparison, "stable_tools", return_value=True))
            patches.enter_context(patch.object(comparison, "current_applicability", return_value={"boundary": "synthetic measurement control; actual applicability has dedicated identity tests"}))
            patches.enter_context(patch.object(comparison, "wizzy_allocation_rows", return_value=[{"assessment": {"rows": 1}}]))
            patches.enter_context(patch.object(comparison, "allocation_rows", return_value=[{"case": 0}]))
            patches.enter_context(patch.object(comparison, "run", side_effect=process))
            patches.enter_context(patch("sys.stdout", new_callable=io.StringIO))
            if failure or family == "arrays":
                with self.assertRaises(ValueError):
                    comparison.measure(record, build_receipt, receipt, 2, 0, 10, family)
            else:
                comparison.measure(record, build_receipt, receipt, 2, 0, 10, family)
        return json.loads(record.read_text()), observed

    def test_numeric_required_success_and_native_refusal_have_distinct_status(self):
        with tempfile.TemporaryDirectory() as directory:
            record, commands = self.measured_control(Path(directory), "numeric-sequences")
            self.assertTrue(record["complete"])
            entry = record["records"][0]
            self.assertEqual(entry["outcome"], "pass-original-and-explicit-extensions")
            self.assertEqual(entry["native_diagnostic"]["outcome"], "refused")
            self.assertIsNone(entry["native_diagnostic"]["metrics"])
            self.assertIn("full-domain native qualification pending", entry["native_diagnostic"]["requirement_class"])
            self.assertEqual(len(entry["correctness"]), 5)
            self.assertEqual(len(entry["allocations"]), 4)
            self.assertTrue(any("--tree-walk" in command for command in commands))
            artifact = entry["native_diagnostic"]["process"]["stdout_artifact"]
            self.assertEqual(Path(artifact["path"]).read_text(), "partial native diagnostic")

    def test_wrong_partial_timeout_and_panic_required_results_never_complete(self):
        for failure in ("wrong", "timeout", "panic"):
            with tempfile.TemporaryDirectory() as directory:
                record, commands = self.measured_control(Path(directory), "numeric-sequences", failure)
                self.assertFalse(record["complete"])
                self.assertEqual(record["records"][0]["outcome"], "correctness-failed")
                self.assertEqual(len(commands), 1)
                self.assertEqual(len(record["records"][0]["correctness"]), 1)

    def test_arrays_native_population_remains_required(self):
        with tempfile.TemporaryDirectory() as directory:
            record, _ = self.measured_control(Path(directory), "arrays")
            self.assertFalse(record["complete"])
            self.assertEqual(record["records"][0]["outcome"], "allocation-failed")
            self.assertEqual(record["records"][0]["allocations"][-1]["language"], "wizzy-native")
            self.assertNotIn("native_diagnostic", record["records"][0])

    def test_closed_family_selection_is_consumed(self):
        with patch.object(comparison, "inventory", return_value=({"denominator": 150, "problems": []}, [])) as called, patch("sys.stdout", new_callable=io.StringIO) as output:
            self.assertEqual(comparison.main(["--inventory", "--family", "numeric-sequences"]), 0)
            called.assert_called_once_with("numeric-sequences")
            self.assertEqual(json.loads(output.getvalue())["family"], "numeric-sequences")
        for args in (["--inventory", "--family", "unknown"], ["--inventory", "--unknown"]):
            with patch("sys.stderr"), self.assertRaises(SystemExit):
                comparison.main(args)

    def test_stale_family_helper_and_oracle_receipts_are_refused_before_execution(self):
        fields = {"tag": "WZAUDIT", "schema": 1, "family": "numeric-sequences", "complete": True,
                  "tools": {}, "source_bindings": {"driver": "bound"}, "compiler_inputs": {},
                  "build_environment": {}, "go_environment": {}, "builds": [],
                  "input_bindings": {"comparison_inputs.py": "bound", "numeric_sequence_oracles.py": "bound"},
                  "tools_stable": True, "source_stable": True, "compiler_inputs_stable": True, "comparison_inputs_stable": True}
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "builds.json"
            for mutate in (lambda x: x.update(family="arrays"),
                           lambda x: x["input_bindings"].update({"comparison_inputs.py": "stale"}),
                           lambda x: x["input_bindings"].update({"numeric_sequence_oracles.py": "stale"}),
                           lambda x: x["source_bindings"].update(driver="stale")):
                bad = copy.deepcopy(fields)
                mutate(bad)
                path.write_text(json.dumps(bad))
                with patch.object(comparison, "check_drivers", return_value=fields["source_bindings"]), patch.object(comparison, "input_bindings", return_value=fields["input_bindings"]), patch.object(comparison, "run") as execution:
                    with self.assertRaises(ValueError):
                        comparison.load_builds(path, {}, "numeric-sequences")
                    execution.assert_not_called()

    def test_real_process_success_failure_panic_and_timeout_are_distinct(self):
        good = comparison.run([sys.executable, "-c", "print('R 1')"], 10)
        self.assertTrue(comparison.successful(good))
        scripts = ("import sys; print('R 1', flush=True); sys.exit(2)",
                   "import sys; print('R 1', flush=True); print('panicked at control', file=sys.stderr)",
                   "import time; print('R 1', flush=True); time.sleep(3)")
        with tempfile.TemporaryDirectory() as directory:
            for index, script in enumerate(scripts):
                result = comparison.run([sys.executable, "-c", script], 0.5 if index == 2 else 10)
                self.assertFalse(comparison.successful(result))
                self.assertEqual(result["stdout"], "R 1\r\n" if sys.platform == "win32" else "R 1\n")
                retained = comparison.retain_process(result, Path(directory), str(index))
                self.assertEqual(Path(retained["stdout_artifact"]["path"]).read_text(), "R 1\n")
                self.assertEqual(comparison.sha256(retained["stdout_artifact"]["path"]), retained["stdout_artifact"]["sha256"])
            self.assertTrue(result["timeout"])


if __name__ == "__main__":
    unittest.main()
