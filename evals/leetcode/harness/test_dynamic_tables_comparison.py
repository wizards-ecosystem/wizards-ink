"""WZAUDIT: original dynamic-table domains and complete result relations."""

import json
from pathlib import Path
import re
import unittest

import dynamic_table_oracles as oracle
from retained import needs_retained


def word(text):
    return oracle.string_wire(text)


class TransportTests(unittest.TestCase):
    def test_counted_vectors_strings_and_matrices_refuse_malformed_framing(self):
        malformed = [
            (309, [2, 1]), (309, [1, 1, 1]), (309, []), (309, [-1]),
            (115, [1, 97]), (115, [1, 97, 1, 97, 0]), (10, [2, 97]),
            (329, [2, 2, 1, 2, 3]), (329, [1]), (329, [1, 2, 5, 6, 7]),
            (647, [3, 97, 97]),
        ]
        for problem, values in malformed:
            with self.subTest(problem=problem, values=values), self.assertRaises(ValueError):
                oracle.validate_input(problem, values, 0)

    def test_strings_travel_as_code_points_and_matrices_row_major(self):
        self.assertEqual(oracle.validate_input(115, word("rabbbit") + word("rabbit"), 0),
                         ([114, 97, 98, 98, 98, 105, 116], [114, 97, 98, 98, 105, 116]))
        self.assertEqual(oracle.validate_input(329, [2, 3, 1, 2, 3, 4, 5, 6], 0), ([[1, 2, 3], [4, 5, 6]],))

    def test_unused_parameters_must_be_zero_and_used_ones_are_admitted(self):
        for problem, values in ((309, [1, 5]), (312, [1, 5]), (416, [2, 1, 1]), (647, word("a")),
                                (10, word("a") + word("a")), (329, [1, 1, 7])):
            with self.subTest(problem=problem), self.assertRaises(ValueError):
                oracle.validate_input(problem, values, 1)
        oracle.validate_input(518, [1, 1], 5000)
        oracle.validate_input(494, [1, 1], -1)


class AdmissionTests(unittest.TestCase):
    def test_original_bounds_are_enforced(self):
        invalid = [
            (309, [1, 1001], 0), (309, [1, -1], 0), (309, [5001, *([0] * 5001)], 0),
            (518, [1, 0], 5), (518, [1, 5001], 5), (518, [2, 3, 3], 6), (518, [1, 1], 5001), (518, [1, 1], -1),
            (518, [301, *range(1, 302)], 5),
            (494, [21, *([0] * 21)], 0), (494, [1, 1001], 1), (494, [2, 600, 401], 1), (494, [1, 1], 1001),
            (115, word("") + word("a"), 0), (115, word("a1") + word("a"), 0), (115, word("a" * 1001) + word("a"), 0),
            (10, word("A") + word("a"), 0), (10, word("a") + word("*a"), 0), (10, word("a") + word("a**"), 0),
            (10, word("a" * 21) + word("a"), 0), (10, word("a") + word("a+"), 0),
            (312, [1, 101], 0), (312, [301, *([1] * 301)], 0), (312, [0], 0),
            (329, [1, 1, -1], 0), (329, [1, 1, 2 ** 31], 0), (329, [201, 1, *([0] * 201)], 0), (329, [0, 0], 0),
            (416, [1, 0], 0), (416, [1, 101], 0), (416, [201, *([1] * 201)], 0),
            (647, word("A"), 0), (647, word("a" * 1001), 0), (647, word(""), 0),
        ]
        for problem, values, parameter in invalid:
            with self.subTest(problem=problem, values=values[:6], parameter=parameter), self.assertRaises(ValueError):
                oracle.validate_input(problem, values, parameter)

    def test_promised_32_bit_answers_are_required(self):
        oracle.validate_input(518, [300, *range(700, 1000)], 5000)
        with self.assertRaises(ValueError):
            oracle.validate_input(518, [12, 1, 2, 5, 10, 20, 50, 100, 200, 500, 1000, 2000, 5000], 5000)
        oracle.validate_input(115, word("a" * 260 + "B" * 740) + word("aaaB"), 0)
        with self.assertRaises(ValueError):
            oracle.validate_input(115, word("a" * 1000) + word("aaaa"), 0)

    def test_partial_counts_past_64_bits_are_lawful_inputs(self):
        self.assertEqual(oracle.expected(518, [300, *range(2, 601, 2)], 4999), 0)
        self.assertEqual(oracle.expected(115, word("a" * 1000) + word("a" * 999 + "Z"), 0), 0)


class ExpectationTests(unittest.TestCase):
    def test_hand_checked_answers(self):
        checks = [
            (309, [5, 1, 2, 3, 0, 2], 0, 3), (309, [3, 1000, 0, 1000], 0, 1000),
            (518, [3, 1, 2, 5], 5, 4), (518, [1, 2], 3, 0), (518, [1, 10], 10, 1), (518, [1, 1], 0, 1),
            (494, [5, 1, 1, 1, 1, 1], 3, 5), (494, [1, 1], 1, 1), (494, [20, *([0] * 20)], 0, 2 ** 20),
            (115, word("rabbbit") + word("rabbit"), 0, 3), (115, word("babgbag") + word("bag"), 0, 5),
            (10, word("aa") + word("a"), 0, False), (10, word("aa") + word("a*"), 0, True),
            (10, word("ab") + word(".*"), 0, True), (10, word("mississippi") + word("mis*is*p*."), 0, False),
            (312, [4, 3, 1, 5, 8], 0, 167), (312, [2, 1, 5], 0, 10), (312, [3, 100, 100, 100], 0, 1010100),
            (329, [3, 3, 9, 9, 4, 6, 6, 8, 2, 1, 1], 0, 4), (329, [3, 3, 3, 4, 5, 3, 2, 6, 2, 2, 1], 0, 4),
            (329, [1, 1, 1], 0, 1), (329, matrix_snake(200, 200), 0, 40000),
            (416, [4, 1, 5, 11, 5], 0, True), (416, [4, 1, 2, 3, 5], 0, False),
            (647, word("abc"), 0, 3), (647, word("aaa"), 0, 6), (647, word("a" * 1000), 0, 500500),
        ]
        for problem, values, parameter, answer in checks:
            with self.subTest(problem=problem, values=values[:8]):
                self.assertEqual(oracle.expected(problem, values, parameter), answer)

    def test_small_domain_brute_force_agrees_with_the_maximum_formulations(self):
        for label, values, parameter in oracle.small_309():
            prices, = oracle.validate_input(309, values, parameter)
            self.assertEqual(oracle.profit_by_suffix(prices), oracle.expected(309, values, parameter), label)
        for label, values, parameter in oracle.small_518():
            coins, = oracle.validate_input(518, values, parameter)
            self.assertEqual(oracle.count_by_prefix_table(coins, parameter), oracle.count_by_choice(tuple(coins), parameter))
        for label, values, parameter in oracle.small_312():
            nums = tuple(oracle.validate_input(312, values, parameter)[0])
            self.assertEqual(oracle.coins_by_memo(nums), oracle.coins_by_order(nums), label)
        for label, values, parameter in oracle.small_329():
            grid, = oracle.validate_input(329, values, parameter)
            self.assertEqual(oracle.path_by_value_order(grid), oracle.expected(329, values, parameter), label)
        for label, values, parameter in oracle.small_647():
            text, = oracle.validate_input(647, values, parameter)
            self.assertEqual(oracle.palindromes_by_manacher(text), oracle.expected(647, values, parameter), label)

    def test_pattern_expectations_agree_with_the_python_regular_expression_engine(self):
        for label, values, parameter in [*oracle.small_10(), *oracle.maximum_10()]:
            s, p = (bytes(v).decode() for v in oracle.validate_input(10, values, parameter))
            self.assertEqual(oracle.expected(10, values, parameter), re.fullmatch(p, s) is not None, label)

    def test_maximum_domains_reach_every_original_dimension(self):
        sizes = {problem: [oracle.validate_input(problem, values, parameter)
                           for _, values, parameter in oracle.PROBLEMS[problem]["maximum"]()] for problem in oracle.IDS}
        self.assertEqual(max(len(d[0]) for d in sizes[309]), 5000)
        self.assertEqual(max(len(d[0]) for d in sizes[518]), 300)
        self.assertEqual(max(max(d[0]) for d in sizes[518]), 5000)
        self.assertEqual(max(len(d[0]) for d in sizes[494]), 20)
        self.assertEqual(max(sum(d[0]) for d in sizes[494]), 1000)
        self.assertEqual(max(len(d[0]) for d in sizes[115]), 1000)
        self.assertEqual(max(len(d[1]) for d in sizes[115]), 1000)
        self.assertEqual({len(d[0]) for d in sizes[10]} | {len(d[1]) for d in sizes[10]}, {19, 20})
        self.assertEqual(max(len(d[0]) for d in sizes[312]), 300)
        self.assertEqual({(len(d[0]), len(d[0][0])) for d in sizes[329]} >= {(200, 200), (1, 200), (200, 1)}, True)
        self.assertEqual(max(v for d in sizes[329] for row in d[0] for v in row), 2 ** 31 - 1)
        self.assertEqual(max(len(d[0]) for d in sizes[416]), 200)
        self.assertEqual(max(len(d[0]) for d in sizes[647]), 1000)


def matrix_snake(rows, cols):
    return oracle.matrix_wire(oracle.snake(rows, cols, 0))


class CompleteResultTests(unittest.TestCase):
    def test_wrong_scalar_and_boolean_outputs_are_refused(self):
        rows = [(309, [5, 1, 2, 3, 0, 2], 0, [3]), (518, [3, 1, 2, 5], 5, [4]),
                (10, word("aa") + word("a*"), 0, [1]), (416, [4, 1, 2, 3, 5], 0, [0]),
                (329, [1, 1, 7], 0, [1])]
        for problem, values, parameter, correct in rows:
            oracle.validate_output(problem, values, parameter, correct)
            for wrong in ([], [correct[0] + 1], correct + [0], [True], [2] if correct[0] in (0, 1) else [-1]):
                with self.subTest(problem=problem, wrong=wrong), self.assertRaises(ValueError):
                    oracle.validate_output(problem, values, parameter, wrong)

    def test_only_primary_outputs_are_admitted(self):
        for original in (False, 0, 1, None, "original"):
            with self.subTest(original=original), self.assertRaises(ValueError):
                oracle.validate_output(309, [1, 5], 0, [0], original=original)
        with self.assertRaises(ValueError):
            oracle.validate_output(309, [1, 5], 0, [0], analytic=0)


class InventoryTests(unittest.TestCase):
    def document(self):
        return json.loads((Path(__file__).resolve().parents[1] /
                           "comparisons/dynamic-tables/cases.json").read_bytes())

    @needs_retained
    def test_compact_inventory_consumes_full_maxima_and_fixed_native_inputs(self):
        rows = oracle.cases(self.document())
        self.assertEqual({row["problem"] for row in rows}, set(oracle.IDS))
        self.assertEqual(sum(row["native_diagnostic"] for row in rows), len(oracle.IDS))
        for problem in oracle.IDS:
            count = sum(row["problem"] == problem for row in rows)
            self.assertTrue(any(row["name"].startswith(f"maximum-{problem}-") for row in rows))
            self.assertLess(count, 800, problem)

    @needs_retained
    def test_unknown_inventory_fields_and_altered_native_payloads_are_refused(self):
        for mutation in (lambda d: d.update(ignored=True), lambda d: d.update(schema=True),
                         lambda d: d["small_domains"].pop(),
                         lambda d: d["cases"][0].update(domain="extension"),
                         lambda d: d["cases"][0]["input"]["values"].append(9),
                         lambda d: d["native_diagnostics"].pop()):
            bad = self.document()
            mutation(bad)
            with self.assertRaises(ValueError):
                oracle.cases(bad)


if __name__ == "__main__":
    unittest.main()
