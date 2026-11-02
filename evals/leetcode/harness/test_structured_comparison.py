"""WZAUDIT: original structured domains and complete result relations."""

import copy
import json
from pathlib import Path
import unittest

import structured_oracles as oracle
from retained import needs_retained


class DomainAndRepresentationTests(unittest.TestCase):
    def test_tree_transport_preserves_nulls_labels_and_order(self):
        nodes = [[7, None, 1], [-100, 2, None], [100, None, None]]
        wire = oracle.tree_wire(nodes)
        self.assertEqual(oracle.decode_input(104, wire), (nodes,))
        for wrong in ([1, 0], [2, 1, 7, 0], [2, 0, 1, 7], [2, 1, 7, 3], [1, 1], [1, 1, 7, 8]):
            with self.subTest(wrong=wrong), self.assertRaises(ValueError):
                oracle.validate_input(104, wrong, 0)

    def test_signed_label_endpoints_and_ancestor_duplicates_are_observed(self):
        controls = [(wire, parameter) for label, wire, parameter in oracle.small_inputs(98)
                    if label.startswith("label-boundary-")]
        self.assertEqual([oracle.expected(98, wire, parameter) for wire, parameter in controls],
                         [True, True, True, False, False, False, False])
        for value in (-2147483649, 2147483648):
            with self.assertRaises(ValueError):
                oracle.validate_input(98, [1, 1, value], 0)
        for value in (-101, 101):
            with self.assertRaises(ValueError):
                oracle.validate_input(104, [1, 1, value], 0)

    def test_all_original_10000_node_tree_populations_are_lawful(self):
        for problem in (98, 104):
            for name, wire, parameter in oracle.maximum_inputs(problem):
                with self.subTest(problem=problem, name=name):
                    nodes, = oracle.validate_input(problem, wire, parameter)
                    self.assertEqual(len(nodes), 10000)
                    labels = {row[0] for row in nodes}
                    if problem == 98 and not name.endswith("deep-duplicate"):
                        self.assertTrue({-2147483648, 2147483647} <= labels)
                    elif problem == 104:
                        self.assertTrue({-100, 100} <= labels)
                    answer = oracle.expected(problem, wire, parameter)
                    self.assertEqual(answer, not name.endswith("deep-duplicate") if problem == 98
                                     else (14 if name == "width" else 10000))

    def test_semantic_domain_errors_are_refused_before_dispatch(self):
        invalid = [
            (39, [8, 2, 3, 4, 5, 6, 7, 8, 9], 40),
            (39, [2, 2, 2], 7), (40, [1, 0], 1),
            (146, [1, 0, 10001, 0], 1), (146, [1, 0, 0, 100001], 1),
            (295, [1, 1], 0), (295, [1, 0, -100001], 0),
            (207, [2, 0, 1, 0, 1], 2), (207, [1, 0, 2], 2),
            (242, [1, 65, 1, 97], 0), (242, [0, 0], 0),
            (743, [2, 1, 1, 1, 0], 1), (743, [2, 2, 1, 2, 0, 1, 2, 1], 1),
            (853, [2, 1, 1, 1, 2], 4), (853, [1, 4, 1], 4),
            (1046, [1, 0], 0),
        ]
        for problem, values, parameter in invalid:
            with self.subTest(problem=problem, values=values), self.assertRaises(ValueError):
                oracle.validate_input(problem, values, parameter)
        for original in (False, 0, 1, None, "original"):
            with self.subTest(original=original), self.assertRaises(ValueError):
                oracle.validate_output(1046, [1, 3], 0, [3], original=original)

    def test_independent_tree_equality_distinguishes_shape_from_payload(self):
        first = [[7, 1, None], [3, None, None]]
        same = copy.deepcopy(first)
        right = [[7, None, 1], [3, None, None]]
        changed = [[7, 1, None], [4, None, None]]
        for second, answer in ((same, True), (right, False), (changed, False), ([], False)):
            wire = oracle.tree_wire(first) + oracle.tree_wire(second)
            self.assertEqual(oracle.expected(100, wire, 0), answer)
        self.assertTrue(oracle.expected(100, [0, 0], 0))


class CompleteResultTests(unittest.TestCase):
    def test_combination_multiplicity_and_reuse_relations(self):
        oracle.validate_output(39, [4, 2, 3, 6, 7], 7, [2, 3, 2, 2, 3, 1, 7])
        for wrong in ([1, 1, 7], [3, 3, 2, 2, 3, 1, 7, 1, 7], [2, 2, 3, 4, 1, 7]):
            with self.subTest(wrong=wrong), self.assertRaises(ValueError):
                oracle.validate_output(39, [4, 2, 3, 6, 7], 7, wrong)
        oracle.validate_output(40, [3, 1, 1, 2], 2, [2, 2, 1, 1, 1, 2])
        with self.assertRaises(ValueError):
            oracle.validate_output(40, [3, 1, 1, 2], 2, [3, 2, 1, 1, 2, 1, 1, 1, 2])

    def test_permutation_and_subset_duplicates_are_not_deduplicated(self):
        oracle.validate_output(46, [2, 1, 2], 0, [2, 2, 1, 2, 2, 2, 1])
        with self.assertRaises(ValueError):
            oracle.validate_output(46, [2, 1, 2], 0, [2, 2, 1, 2, 2, 1, 2])
        oracle.validate_output(90, [2, 1, 1], 0, [3, 0, 1, 1, 2, 1, 1])
        with self.assertRaises(ValueError):
            oracle.validate_output(90, [2, 1, 1], 0, [4, 0, 1, 1, 1, 1, 2, 1, 1])

    def test_every_state_command_result_is_required(self):
        lru = [5, 0, 1, 2, 1, 1, 0, 2, 3, 1, 1, 1, 2]
        correct = [5, 0, 1, 2, 0, 1, -1, 1, 3]
        oracle.validate_output(146, lru, 1, correct)
        for wrong in ([3, 1, 2, 1, -1, 1, 3], correct + [0], [5, 0, 1, 2, 0, 1, 2, 1, 3]):
            with self.subTest(wrong=wrong), self.assertRaises(ValueError):
                oracle.validate_output(146, lru, 1, wrong)
        oracle.validate_output(295, [4, 0, -100000, 1, 0, 100000, 1], 0,
                               [4, 0, 1, -200000, 0, 1, 0])

    def test_level_order_keeps_order_and_full_levels(self):
        wire = oracle.tree_wire([[0, 1, 2], [-1, None, None], [1, None, None]])
        oracle.validate_output(102, wire, 0, [2, 1, 0, 2, -1, 1])
        for wrong in ([2, 1, 0, 2, 1, -1], [1, 1, 0], [2, 1, 0, 2, -1, 1, 0]):
            with self.subTest(wrong=wrong), self.assertRaises(ValueError):
                oracle.validate_output(102, wire, 0, wrong)

    def test_rational_fleet_ties_zero_edges_and_frequency_smashing(self):
        self.assertEqual(oracle.expected(853, [2, 2, 0, 1, 2], 4), 1)
        self.assertEqual(oracle.expected(853, [2, 0, 1, 999999, 999998], 1000000), 1)
        self.assertEqual(oracle.expected(853, [2, 0, 1, 1000000, 999999], 999999), 2)
        self.assertEqual(oracle.expected(743, [3, 2, 1, 2, 0, 2, 3, 0], 1), 0)
        self.assertEqual(oracle.expected(743, [3, 1, 1, 2, 0], 1), -1)
        for stones, answer in (([2, 7, 4, 1, 8, 1], 1), ([1000] * 30, 0), ([1000] * 29, 1000)):
            self.assertEqual(oracle.expected(1046, [len(stones), *stones], 0), answer)


class InventoryTests(unittest.TestCase):
    def document(self):
        return json.loads((Path(__file__).resolve().parents[1] /
                           "comparisons/structured-algorithms/cases.json").read_bytes())

    @needs_retained
    def test_compact_inventory_consumes_full_maxima_and_fixed_native_inputs(self):
        rows = oracle.cases(self.document())
        self.assertEqual({row["problem"] for row in rows}, set(oracle.IDS))
        self.assertEqual(sum(row["native_diagnostic"] for row in rows), 17)
        self.assertTrue(all(any(row["name"].startswith(f"maximum-{problem}-") for row in rows)
                            for problem in oracle.IDS))

    @needs_retained
    def test_unknown_inventory_fields_and_altered_native_payloads_are_refused(self):
        for mutation in (lambda d: d.update(ignored=True), lambda d: d.update(schema=True),
                         lambda d: d["small_domains"].pop(),
                         lambda d: d["cases"][0].update(domain="extension"),
                         lambda d: d["cases"][0]["input"]["values"].append(9)):
            bad = self.document()
            mutation(bad)
            with self.assertRaises(ValueError):
                oracle.cases(bad)


if __name__ == "__main__":
    unittest.main()
