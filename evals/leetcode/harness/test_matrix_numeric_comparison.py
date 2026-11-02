"""WZAUDIT: original-domain and complete-output controls."""

import copy
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import compare_arrays as comparison
import matrix_numeric_oracles as oracle
from retained import needs_retained


class FixedInventoryTests(unittest.TestCase):
    def document(self):
        path = Path(__file__).resolve().parents[1] / "comparisons/matrix-numeric-algorithms/cases.json"
        return json.loads(path.read_bytes())

    @needs_retained
    def test_actual_compact_inventory_admits_all_domains_and_fixed_diagnostics(self):
        selected = oracle.cases(self.document())
        self.assertEqual({v["problem"] for v in selected}, set(oracle.IDS))
        self.assertEqual(len([v for v in selected if v["native_diagnostic"]]), 17)

    @needs_retained
    def test_altered_lawful_native_input_is_refused(self):
        document = self.document()
        changed = next(v for v in document["cases"] if v["name"] == "lc136-native-primary-example")
        changed["input"] = {"kind": "literal", "values": [1, 9]}
        with self.assertRaises(ValueError):
            oracle.cases(document)

    @needs_retained
    def test_inventory_unknown_fields_schema_and_nonprimary_cases_are_refused(self):
        for mutate in (lambda d: d.update(ignored=True), lambda d: d.update(schema=True),
                       lambda d: d["cases"][0].update(domain="extension"),
                       lambda d: d["cases"][0]["input"].update(ignored=True),
                       lambda d: d["small_domains"].pop(),
                       lambda d: d["native_diagnostics"].pop()):
            bad = self.document()
            mutate(bad)
            with self.assertRaises(ValueError):
                oracle.cases(bad)


class RunnerBoundaries(unittest.TestCase):
    @needs_retained
    def test_real_family_dispatch_consumes_the_selected_inventory(self):
        with patch("sys.stdout", new_callable=io.StringIO) as output:
            self.assertEqual(comparison.main(["--inventory", "--family", "matrix-numeric-algorithms"]), 0)
        document = json.loads(output.getvalue())
        self.assertEqual(document["family"], "matrix-numeric-algorithms")
        self.assertEqual(document["denominator"], 150)
        self.assertEqual(document["selected"], 17)

    @needs_retained
    def test_all_original_solver_and_helper_regions_are_preserved(self):
        contract = comparison.load_contract(family="matrix-numeric-algorithms")
        self.assertEqual(len(comparison.check_drivers(contract, "matrix-numeric-algorithms")), 69)
        count = 0
        for row in contract["problems"]:
            source = (comparison.REPO / row["source"]).read_bytes().decode()
            driver = (comparison.MATRIX_NUMERIC / row["directory"] / "main.wzi").read_bytes().decode()
            for name in [row["solver"], *[h["name"] for h in row["helpers"]]]:
                self.assertEqual(comparison.named_region(source, "fn", name), comparison.named_region(driver, "fn", name))
                count += 1
        self.assertEqual(count, 25)

    @needs_retained
    def test_stale_contract_helper_and_full_region_hashes_are_refused(self):
        document = comparison.load_contract(family="matrix-numeric-algorithms")
        for mutate in (lambda d: d.update(family="text-algorithms"),
                       lambda d: d.update(ignored=True),
                       lambda d: d["problems"][0].update(solver_region_sha256="0" * 64),
                       lambda d: d["problems"][0]["helpers"][0].update(region_sha256="0" * 64),
                       lambda d: d["problems"][0]["helpers"].pop()):
            bad = copy.deepcopy(document)
            mutate(bad)
            with tempfile.TemporaryDirectory() as directory:
                path = Path(directory) / "contract.json"
                path.write_text(json.dumps(bad), encoding="utf-8")
                with self.assertRaises(ValueError):
                    comparison.load_contract(path, "matrix-numeric-algorithms")

    def test_stale_family_recipe_oracle_helper_receipt_fails_before_execution(self):
        source = {"driver": "bound"}
        inputs = {"comparison_inputs.py": "bound", "matrix_numeric_oracles.py": "bound",
                  "cases.json": "bound", "rust_allocation.rs": "bound"}
        good = {"tag": "WZAUDIT", "schema": 1, "family": "matrix-numeric-algorithms", "complete": True,
                "tools": {}, "source_bindings": source, "compiler_inputs": {}, "build_environment": {},
                "go_environment": {}, "builds": [], "input_bindings": inputs,
                "tools_stable": True, "source_stable": True, "compiler_inputs_stable": True,
                "comparison_inputs_stable": True}
        changes = [lambda d: d.update(family="arrays"), lambda d: d.update(schema=True),
                   lambda d: d["source_bindings"].update(driver="stale")]
        changes.extend(lambda d, key=key: d["input_bindings"].update({key: "stale"}) for key in inputs)
        for mutate in changes:
            bad = copy.deepcopy(good)
            mutate(bad)
            with tempfile.TemporaryDirectory() as directory:
                path = Path(directory) / "builds.json"
                path.write_text(json.dumps(bad), encoding="utf-8")
                with patch.object(comparison, "check_drivers", return_value=source), patch.object(comparison, "input_bindings", return_value=inputs), patch.object(comparison, "run") as invoked:
                    with self.assertRaises(ValueError):
                        comparison.load_builds(path, {}, "matrix-numeric-algorithms")
                    invoked.assert_not_called()

    def test_transport_and_complete_result_framing(self):
        selected = [{"name": "half", "problem": 4, "numbers": [1, -1, 1, 0], "parameter": 0,
                     "domain": "original", "analytic": None, "native_diagnostic": False}]
        self.assertEqual(comparison.encode_cases(selected), "0 1 -1 1 0\n")
        self.assertEqual(comparison.assess(selected, "R -1\n", "matrix-numeric-algorithms")["rows"], 1)
        for text in ("R -01\n", "R +1\n", "R  -1\n", "R -1\nR -1\n", "R none\n", "R -1 0\n"):
            with self.assertRaises(ValueError):
                comparison.assess(selected, text, "matrix-numeric-algorithms")

    @needs_retained
    def test_negative_happy_input_is_refused_before_any_driver_dispatch(self):
        contract = comparison.load_contract(family="matrix-numeric-algorithms")
        document = json.loads((comparison.MATRIX_NUMERIC / "cases.json").read_bytes())
        row = next(row for row in document["cases"] if row["problem"] == 202)
        row["parameter"] = -1
        with tempfile.TemporaryDirectory() as directory:
            folder = Path(directory)
            (folder / "contract.json").write_text(json.dumps(contract), encoding="utf-8")
            (folder / "cases.json").write_text(json.dumps(document), encoding="utf-8")
            output = folder / "unexecuted.json"
            with patch.object(comparison, "MATRIX_NUMERIC", folder), patch.object(comparison, "run") as invoked:
                with self.assertRaises(ValueError):
                    comparison.measure(output, folder / "unread-builds.json", folder / "unread-wzi.json", 3, 1, 10,
                                       "matrix-numeric-algorithms")
                invoked.assert_not_called()
            self.assertFalse(output.exists())

    def test_actual_python_allocation_row_consumer_and_wrong_metric_twin(self):
        row = {"case": 0, "current_tracked_bytes": 0, "peak_tracked_bytes": 64,
               "boundary": "solver after input construction; one unmeasured warmup; tracemalloc traced bytes, not process RSS"}
        self.assertEqual(comparison.allocation_rows("python", json.dumps(row), 1), [row])
        wrong = dict(row)
        wrong["traced_net_bytes"] = wrong.pop("current_tracked_bytes")
        with self.assertRaises(ValueError):
            comparison.allocation_rows("python", json.dumps(wrong), 1)


class OriginalDomainTests(unittest.TestCase):
    def test_median_half_integer_and_boundaries(self):
        for numbers, answer in (([1, -1, 1, 0], -1), ([1, -1000000, 1, 1000000], 0),
                                ([0, 1, 1000000], 2000000)):
            oracle.validate_input(4, numbers, 0)
            oracle.validate_output(4, numbers, 0, [answer])
        with self.assertRaises(ValueError):
            oracle.validate_input(4, [0, 0], 0)

    def test_path_answer_promise_is_independent_and_not_capped(self):
        oracle.validate_input(62, [100], 1)
        oracle.validate_output(62, [100], 1, [1])
        oracle.validate_input(62, [17], 17)
        self.assertEqual(oracle.expected(62, [17], 17), 601080390)
        with self.assertRaises(ValueError):
            oracle.validate_input(62, [100], 100)

    def test_zero_digits_and_complete_carry(self):
        oracle.validate_input(66, [1, 0], 0)
        oracle.validate_output(66, [1, 0], 0, [1])
        oracle.validate_output(66, [100, *([9] * 100)], 0, [1, *([0] * 100)])
        with self.assertRaises(ValueError):
            oracle.validate_input(66, [2, 0, 1], 0)
        with self.assertRaises(ValueError):
            oracle.validate_output(66, [100, *([9] * 100)], 0, [0] * 100)

    def test_closed_intervals_and_unspecified_merge_order(self):
        values = [4, 1, 2, 8, 15, 3, 6, 10, 18]
        oracle.validate_input(56, values, 0)
        oracle.validate_output(56, values, 0, [3, 15, 18, 1, 6, 8, 10])
        oracle.validate_output(56, [2, 1, 4, 4, 5], 0, [1, 1, 5])
        self.assertEqual(oracle.interval_union([(1, 1), (2, 2)]), [(1, 1), (2, 2)])
        for wrong in ([2, 1, 6, 8, 18], [4, 1, 3, 2, 6, 8, 10, 15, 18]):
            with self.assertRaises(ValueError):
                oracle.validate_output(56, values, 0, wrong)
        oracle.validate_output(57, [2, 5, 2, 1, 6, 3, 9], 0, [2, 1, 5, 6, 9])
        with self.assertRaises(ValueError):
            oracle.validate_output(57, [2, 5, 2, 1, 6, 3, 9], 0, [2, 6, 9, 1, 5])

    def test_wrong_integer_point_union_cannot_hide_a_continuous_gap(self):
        numbers = [2, 1, 2, 1, 2]
        oracle.validate_output(56, numbers, 0, [2, 1, 1, 2, 2])
        with self.assertRaises(ValueError):
            oracle.validate_output(56, numbers, 0, [1, 1, 2])
        oracle.validate_output(56, [2, 1, 2, 2, 3], 0, [1, 1, 3])

    def test_nonprimary_output_assessment_is_refused(self):
        with self.assertRaises(ValueError):
            oracle.validate_output(66, [1, 0], 0, [1], original=False)

    def test_bridge_last_input_rejects_a_no_sort_sweep_answer(self):
        numbers = [3, 4, 1, 2, 5, 2, 4]
        oracle.validate_input(56, numbers, 0)
        oracle.validate_output(56, numbers, 0, [1, 1, 5])
        with self.assertRaises(ValueError):
            oracle.validate_output(56, numbers, 0, [1, 4, 5])

    def test_gas_route_uniqueness_and_simulation_agree(self):
        for gas in ([1], [1, 2, 3, 4, 5], [0, 2, 0], [2, 3, 4]):
            cost = {1: [1], 5: [3, 4, 5, 1, 2], 3: [1, 1, 1]}[len(gas)]
            simulation = []
            for start in range(len(gas)):
                tank = 0
                for offset in range(len(gas)):
                    index = (start + offset) % len(gas)
                    tank += gas[index] - cost[index]
                    if tank < 0:
                        break
                else:
                    simulation.append(start)
            self.assertEqual(oracle.feasible_starts(gas, cost), simulation)
        with self.assertRaises(ValueError):
            oracle.validate_input(134, [2, 1, 1, 1, 1], 0)

    def test_unique_point_relation_preserves_duplicate_multiplicity(self):
        identical_tie = [3, 0, 0, 5, 0, 0, 5]
        oracle.validate_input(973, identical_tie, 1)
        oracle.validate_output(973, identical_tie, 1, [1, 0, 0])
        with self.assertRaises(ValueError):
            oracle.validate_input(973, [2, 1, 0, 0, 1], 1)
        oracle.validate_output(973, identical_tie, 2, [2, 0, 0, 0, 0])
        with self.assertRaises(ValueError):
            oracle.validate_output(973, identical_tie, 2, [1, 0, 0])

    def test_complete_sliding_and_bit_outputs(self):
        oracle.validate_output(239, [8, 1, 3, -1, -3, 5, 3, 6, 7], 3, [3, 3, 5, 5, 6, 7])
        oracle.validate_output(338, [], 5, [0, 1, 1, 2, 1, 2])
        for problem, numbers, parameter, wrong in ((239, [3, 1, 2, 3], 1, [1, 2]),
                                                   (338, [], 5, [0, 1, 1, 2, 1])):
            with self.assertRaises(ValueError):
                oracle.validate_output(problem, numbers, parameter, wrong)

    def test_entire_maximum_bit_and_sliding_outputs_include_the_last_value(self):
        bits = [bin(value).count("1") for value in range(100001)]
        oracle.validate_output(338, [], 100000, bits)
        for wrong in (bits[:-1], bits + [0], bits[:-1] + [bits[-1] + 1]):
            with self.assertRaises(ValueError):
                oracle.validate_output(338, [], 100000, wrong)
        numbers = [100000, *([-10000, 10000] * 50000)]
        answer = numbers[1:]
        oracle.validate_output(239, numbers, 1, answer)
        with self.assertRaises(ValueError):
            oracle.validate_output(239, numbers, 1, answer[:-1] + [answer[-1] - 1])

    def test_histogram_independent_components_and_island_adjacency(self):
        for values in ([2, 1, 5, 6, 2, 3], [3] * 13, [0, 10000] * 20):
            want = max(min(values[a:b]) * (b - a) for a in range(len(values)) for b in range(a + 1, len(values) + 1))
            self.assertEqual(oracle.histogram_area(values), want)
        oracle.validate_output(200, [2, 2, 1, 0, 0, 1], 0, [2])
        oracle.validate_output(200, [2, 2, 1, 1, 1, 1], 0, [1])

    def test_strict_dimensions_integer_types_and_search_interior(self):
        for problem, numbers, parameter in ((54, [2, 2, 1], 0), (54, [-1, 2], 0),
                                            (54, [True, 1, 2], 0), (62, [1], True),
                                            (704, [1, -10000], 0), (704, [2, 1, 1], 0),
                                            (74, [2, 1, 1, 1], 1)):
            with self.assertRaises(ValueError):
                oracle.validate_input(problem, numbers, parameter)
        with self.assertRaises(ValueError):
            oracle.validate_output(202, [], 19, [True])
        oracle.validate_output(202, [], 19, [1])
        oracle.validate_output(202, [], 2, [0])

    def test_singleton_maximum_and_multiplicities(self):
        values = list(range(14999)) * 2 + [-30000]
        oracle.validate_input(136, [len(values), *values], 0)
        oracle.validate_output(136, [len(values), *values], 0, [-30000])
        with self.assertRaises(ValueError):
            oracle.validate_input(136, [4, 1, 1, 2, 2], 0)


if __name__ == "__main__":
    unittest.main()
