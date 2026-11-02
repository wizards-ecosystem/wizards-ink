"""WZAUDIT: interval, bit and matrix domains and complete result relations."""

import json
from pathlib import Path
import unittest

import interval_bit_matrix_oracles as oracle
from retained import needs_retained


class TransportTests(unittest.TestCase):
    def test_framing_errors_and_trailing_values_are_refused(self):
        wrong = [
            (435, []), (435, [2, 1, 2, 3]), (435, [1, 1, 2, 9]), (435, [-1]),
            (1851, [1, 1, 2]), (1851, [1, 1, 2, 2, 1]), (1851, [1, 1, 2, 1, 1, 7]),
            (7, []), (7, [1, 2]), (190, [1, 2]), (191, []), (371, [1]), (371, [1, 2, 3]),
            (48, [2]), (48, [2, 2, 1, 2, 3]), (48, [0, 0]), (73, [1, 2, 1]), (73, [-1, -1, 1]),
            (215, [2, 1]), (215, [1, 1, 1]), (763, [2, 97]), (763, []), (678, [1]), (678, [1, 40, 41]),
        ]
        for problem, values in wrong:
            with self.subTest(problem=problem, values=values), self.assertRaises(ValueError):
                oracle.validate_input(problem, values, 1 if problem == 215 else 0)

    def test_parameters_are_unused_and_only_primary_outputs_are_admitted(self):
        for problem, (values, _) in ((n, row["native"]) for n, row in oracle.PROBLEMS.items() if n != 215):
            with self.subTest(problem=problem), self.assertRaises(ValueError):
                oracle.validate_input(problem, values, 1)
        for k in (0, 7, -1):
            with self.subTest(k=k), self.assertRaises(ValueError):
                oracle.validate_input(215, [6, 3, 2, 1, 5, 6, 4], k)
        for original in (False, 0, 1, None, "original"):
            with self.subTest(original=original), self.assertRaises(ValueError):
                oracle.validate_output(191, [11], 0, [3], original=original)
        for output in ([3.0], ["3"], [True], 3):
            with self.subTest(output=output), self.assertRaises(ValueError):
                oracle.validate_output(191, [11], 0, output)


class AdmissionTests(unittest.TestCase):
    def test_values_outside_the_original_promises_are_refused(self):
        invalid = [
            (435, [0]), (435, [1, 3, 3]), (435, [1, 4, 3]), (435, [1, -50001, 0]), (435, [1, 0, 50001]),
            (435, [100001, *[0, 1] * 100001]),
            (1851, [0, 1, 1]), (1851, [1, 1, 1, 0]), (1851, [1, 0, 1, 1, 1]), (1851, [1, 2, 1, 1, 1]),
            (1851, [1, 1, 10000001, 1, 1]), (1851, [1, 1, 1, 1, 10000001]),
            (7, [2 ** 31]), (7, [-2 ** 31 - 1]),
            (190, [-1]), (190, [2 ** 32]),
            (191, [0]), (191, [2 ** 31]), (191, [-1]),
            (371, [1001, 0]), (371, [0, -1001]),
            (48, [1, 2, 1, 2]), (48, [2, 1, 1, 2]), (48, [1, 1, 1001]), (48, [21, 21, *[0] * 441]),
            (73, [1, 201, *[1] * 201]), (73, [201, 1, *[1] * 201]), (73, [1, 1, 2 ** 31]),
            (73, [1, 1, -2 ** 31 - 1]),
            (215, [1, 10001]), (215, [1, -10001]), (215, [100001, *[0] * 100001]),
            (763, [1, 65]), (763, [1, 123]), (763, [0]), (763, [501, *[97] * 501]),
            (678, [1, 97]), (678, [0]), (678, [101, *[42] * 101]),
        ]
        for problem, values in invalid:
            with self.subTest(problem=problem, values=values[:6]), self.assertRaises(ValueError):
                oracle.validate_input(problem, values, 1 if problem == 215 else 0)

    def test_every_maximum_case_reaches_an_original_bound(self):
        sizes = {435: lambda d: len(d[0]), 1851: lambda d: max(len(d[0]), len(d[1])),
                 48: lambda d: len(d[0]), 73: lambda d: max(len(d[0]), len(d[0][0])),
                 215: lambda d: len(d[0]), 763: lambda d: len(d[0]), 678: lambda d: len(d[0])}
        bounds = {435: 100000, 1851: 100000, 48: 20, 73: 200, 215: 100000, 763: 500, 678: 100}
        for problem, size in sizes.items():
            for name, values, parameter in oracle.PROBLEMS[problem]["maximum"]():
                with self.subTest(problem=problem, name=name):
                    self.assertEqual(size(oracle.validate_input(problem, values, parameter)), bounds[problem])
        extremes = {7: {2 ** 31 - 1, -2 ** 31}, 190: {2 ** 32 - 1}, 191: {2 ** 31 - 1}}
        for problem, wanted in extremes.items():
            seen = {values[0] for _, values, _ in oracle.PROBLEMS[problem]["maximum"]()}
            self.assertTrue(wanted <= seen, problem)
        pairs = {tuple(values) for _, values, _ in oracle.PROBLEMS[371]["maximum"]()}
        self.assertTrue({(1000, 1000), (-1000, -1000)} <= pairs)


class ExpectationTests(unittest.TestCase):
    def test_official_examples(self):
        examples = [
            (435, [4, 1, 2, 2, 3, 3, 4, 1, 3], 1), (435, [3, 1, 2, 1, 2, 1, 2], 2), (435, [2, 1, 2, 2, 3], 0),
            (1851, [4, 1, 4, 2, 4, 3, 6, 4, 4, 4, 2, 3, 4, 5], [3, 3, 1, 4]),
            (1851, [4, 2, 3, 2, 5, 1, 8, 20, 25, 4, 2, 19, 5, 22], [2, -1, 4, 6]),
            (7, [123], 321), (7, [-123], -321), (7, [120], 21),
            (190, [43261596], 964176192), (190, [4294967293], 3221225471), (190, [2147483644], 1073741822),
            (191, [11], 3), (191, [128], 1), (191, [2147483645], 30),
            (371, [1, 2], 3), (371, [2, 3], 5),
            (48, [3, 3, *range(1, 10)], [[7, 4, 1], [8, 5, 2], [9, 6, 3]]),
            (48, [4, 4, 5, 1, 9, 11, 2, 4, 8, 10, 13, 3, 6, 7, 15, 14, 12, 16],
             [[15, 13, 2, 5], [14, 3, 4, 1], [12, 6, 8, 9], [16, 7, 10, 11]]),
            (73, [3, 3, 1, 1, 1, 1, 0, 1, 1, 1, 1], [[1, 0, 1], [0, 0, 0], [1, 0, 1]]),
            (73, [3, 4, 0, 1, 2, 0, 3, 4, 5, 2, 1, 3, 1, 5], [[0, 0, 0, 0], [0, 4, 5, 0], [0, 3, 1, 0]]),
            (763, [24, *map(ord, "ababcbacadefegdehijhklij")], [9, 7, 8]), (763, [10, *map(ord, "eccbbbbdec")], [10]),
            (678, [2, 40, 41], 1), (678, [3, 40, 42, 41], 1), (678, [4, 40, 42, 41, 41], 1),
        ]
        for problem, values, answer in examples:
            with self.subTest(problem=problem, values=values):
                self.assertEqual(oracle.expected(problem, values, 0), answer)
        self.assertEqual(oracle.expected(215, [6, 3, 2, 1, 5, 6, 4], 2), 5)
        self.assertEqual(oracle.expected(215, [9, 3, 2, 3, 1, 2, 4, 5, 5, 6], 4), 4)

    def test_hand_checked_edges(self):
        self.assertEqual(oracle.expected(435, [2, -50000, 0, 0, 50000], 0), 0)
        self.assertEqual(oracle.expected(435, [3, 0, 10, 1, 2, 2, 3], 0), 1)
        self.assertEqual(oracle.expected(1851, [1, 5, 5, 3, 4, 5, 6], 0), [-1, 1, -1])
        self.assertEqual(oracle.expected(1851, [3, 1, 3, 1, 3, 2, 2, 3, 3, 2, 1], 0), [3, 1, 3])
        for x, answer in ((2 ** 31 - 1, 0), (-2 ** 31, 0), (1534236469, 0), (1463847412, 2147483641),
                          (-1463847412, -2147483641), (1563847412, 0), (0, 0)):
            self.assertEqual(oracle.expected(7, [x], 0), answer)
        self.assertEqual(oracle.expected(190, [1], 0), 2 ** 31)
        self.assertEqual(oracle.expected(190, [2 ** 32 - 1], 0), 2 ** 32 - 1)
        self.assertEqual(oracle.expected(191, [2 ** 31 - 1], 0), 31)
        self.assertEqual(oracle.expected(371, [-1000, 1000], 0), 0)
        self.assertEqual(oracle.expected(73, [1, 3, -2 ** 31, 0, 2 ** 31 - 1], 0), [[0, 0, 0]])
        self.assertEqual(oracle.expected(215, [4, 7, 7, 7, 7], 3), 7)
        self.assertEqual(oracle.expected(215, [2, 10000, -10000], 2), -10000)
        self.assertEqual(oracle.expected(763, [4, *map(ord, "abac")], 0), [3, 1])
        self.assertEqual(oracle.expected(763, [7, *map(ord, "zabcbaz")], 0), [7])
        for letters, answer in ((")*", 0), ("*)", 1), ("*(", 0), ("((*", 0), ("(*()", 1)):
            self.assertEqual(oracle.expected(678, [len(letters), *map(ord, letters)], 0), answer)


class WrongOutputTests(unittest.TestCase):
    def test_complete_answers_are_required(self):
        cases = [
            (435, [4, 1, 2, 2, 3, 3, 4, 1, 3], [1], ([0], [2], [1, 1], [])),
            (1851, [4, 1, 4, 2, 4, 3, 6, 4, 4, 4, 2, 3, 4, 5], [3, 3, 1, 4],
             ([3, 3, 4, 1], [3, 3, 1], [3, 3, 1, 4, -1], [4, 3, 3, 1, 4])),
            (7, [1463847412], [2147483641], ([0], [2147483641, 0])),
            (190, [1], [2147483648], ([1], [-2147483648])),
            (191, [11], [3], ([4], [])),
            (371, [-1000, -1000], [-2000], ([2000], [-2000, 0])),
            (48, [2, 2, 1, 2, 3, 4], [2, 2, 3, 1, 2, 4, 2], ([2, 2, 1, 3, 2, 4, 2], [3, 1, 4, 2], [2, 2, 3, 1, 2, 4])),
            (73, [2, 2, 1, 0, 1, 1], [2, 2, 0, 0, 2, 1, 0], ([2, 2, 1, 0, 2, 1, 0], [0, 0, 1, 0], [2, 2, 0, 0, 2, 1, 0, 0])),
            (763, [4, *map(ord, "abac")], [3, 1], ([1, 3], [4], [3, 1, 0], [3])),
            (678, [2, 41, 40], [0], ([1], [], [0, 0])),
        ]
        for problem, values, correct, wrongs in cases:
            oracle.validate_output(problem, values, 0, correct)
            for wrong in wrongs:
                with self.subTest(problem=problem, wrong=wrong), self.assertRaises(ValueError):
                    oracle.validate_output(problem, values, 0, wrong)
        oracle.validate_output(215, [6, 3, 2, 1, 5, 6, 4], 2, [5])
        for wrong in ([6], [4], [5, 6], []):
            with self.subTest(wrong=wrong), self.assertRaises(ValueError):
                oracle.validate_output(215, [6, 3, 2, 1, 5, 6, 4], 2, wrong)


class InventoryTests(unittest.TestCase):
    def document(self):
        return json.loads((Path(__file__).resolve().parents[1] /
                           "comparisons/intervals-bits-matrices/cases.json").read_bytes())

    @needs_retained
    def test_inventory_covers_every_problem_with_small_maximum_and_native_cases(self):
        rows = oracle.cases(self.document())
        self.assertEqual({row["problem"] for row in rows}, set(oracle.IDS))
        self.assertEqual(sum(row["native_diagnostic"] for row in rows), len(oracle.IDS))
        for problem in oracle.IDS:
            for prefix in ("small", "maximum"):
                with self.subTest(problem=problem, prefix=prefix):
                    self.assertTrue(any(row["name"].startswith(f"{prefix}-{problem}-") for row in rows))

    @needs_retained
    def test_unknown_inventory_fields_and_altered_native_payloads_are_refused(self):
        for mutation in (lambda d: d.update(ignored=True), lambda d: d.update(schema=True),
                         lambda d: d["small_domains"].pop(), lambda d: d["maximum_domains"].reverse(),
                         lambda d: d["native_diagnostics"].pop(),
                         lambda d: d["cases"][0].update(domain="extension"),
                         lambda d: d["cases"][0]["input"]["values"].append(9),
                         lambda d: d["cases"].append(dict(d["cases"][0]))):
            bad = self.document()
            mutation(bad)
            with self.assertRaises(ValueError):
                oracle.cases(bad)


if __name__ == "__main__":
    unittest.main()
