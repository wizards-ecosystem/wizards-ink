"""WZAUDIT: original list, trie and stack-design domains and complete result relations."""

import json
from pathlib import Path
import unittest

import list_trie_oracles as oracle
from retained import needs_retained


def words(*commands):
    return oracle.stream(list(commands))


class TransportTests(unittest.TestCase):
    def test_counted_payloads_refuse_missing_and_trailing_values(self):
        malformed = [
            (2, [1, 5]), (2, [1, 5, 1, 5, 7]), (206, [2, 1]), (206, [1, 1, 1]),
            (21, [1, 1, 2, 1]), (23, [2, 1, 1]), (23, [1, 1, 1, 0]), (23, [-1]),
            (19, [3, 1, 2]), (143, [1, 1, 9]), (287, [3, 1, 1]), (25, [2, 1]),
            (155, [1, 0]), (155, [1, 4]), (155, [2, 0, 1]), (155, [1, 0, 1, 3]),
            (208, [1, 0, 2, 97]), (208, [1, 3, 1, 97]), (208, [1, 0, 1, 97, 2]),
            (211, [1, 2, 1, 97]), (211, [1, 0, 2, 97, 98, 1]),
            (212, [1]), (212, [2, 2, 97, 97, 97]), (212, [1, 1, 97, 1, 2, 97]),
            (212, [1, 1, 97, 1, 1, 97, 0]),
        ]
        for problem, values in malformed:
            parameter = {19: 1, 25: 1}.get(problem, 0)
            with self.subTest(problem=problem, values=values), self.assertRaises(ValueError):
                oracle.validate_input(problem, values, parameter)

    def test_unused_parameters_must_be_zero_and_used_ones_are_bounded(self):
        for problem, values in ((21, [1, 1, 1, 2]), (143, [1, 1]), (287, [2, 1, 1]), (155, [1, 0, 1])):
            with self.subTest(problem=problem), self.assertRaises(ValueError):
                oracle.validate_input(problem, values, 1)
        for problem, parameter in ((19, 0), (19, 3), (25, 0), (25, 3)):
            with self.subTest(problem=problem, parameter=parameter), self.assertRaises(ValueError):
                oracle.validate_input(problem, [2, 1, 2], parameter)
        self.assertEqual(oracle.validate_input(19, [2, 1, 2], 2), ([1, 2],))

    def test_strings_travel_as_counted_code_points(self):
        commands, = oracle.validate_input(208, words((0, "apple"), (2, "app")), 0)
        self.assertEqual(commands, [(0, tuple(map(ord, "apple"))), (2, tuple(map(ord, "app")))])
        board, found = oracle.validate_input(212, [1, 2, 97, 98, 2, 1, 98, 2, 98, 97], 0)
        self.assertEqual((board, found), ([(97, 98)], [(98,), (98, 97)]))


class AdmissionTests(unittest.TestCase):
    def test_out_of_domain_inputs_are_refused_before_dispatch(self):
        invalid = [
            (21, [1, 101, 0], 0), (21, [2, 2, 1, 0], 0), (21, [51, *range(51), 0], 0),
            (23, [1, 2, 3, 1], 0), (23, [1, 1, 10001], 0), (23, [10001, *([0] * 10001)], 0),
            (23, [1, 501, *range(501)], 0),
            (19, [0], 1), (19, [1, 101], 1), (19, [31, *range(31)], 1),
            (143, [0], 0), (143, [1, 0], 0), (143, [1, 1001], 0),
            (287, [1, 1], 0), (287, [3, 1, 2, 3], 0), (287, [5, 1, 1, 2, 2, 3], 0),
            (287, [4, 1, 1, 2, 2], 0), (287, [2, 0, 1], 0),
            (25, [0], 1), (25, [1, 1001], 1),
            (155, [1, 1], 0), (155, [1, 2], 0), (155, [3, 0, 1, 1, 3], 0),
            (155, [1, 0, 2147483648], 0), (155, [1, 0, -2147483649], 0),
            (155, [30001, *([0, 1] * 30001)], 0),
            (208, words((0, "")), 0), (208, words((0, "A")), 0), (208, words((1, "a" * 2001)), 0),
            (208, words(*[(0, "a")] * 30001), 0),
            (211, words((0, "a.")), 0), (211, words((1, "...")), 0), (211, words((1, "a" * 26)), 0),
            (211, words((1, "")), 0), (211, words(*[(0, "a")] * 10001), 0),
            (212, oracle.board_wire(["a" * 13], ["a"]), 0), (212, oracle.board_wire(["A"], ["a"]), 0),
            (212, oracle.board_wire(["a"], []), 0), (212, oracle.board_wire(["a"], ["a", "a"]), 0),
            (212, oracle.board_wire(["a"], ["a" * 11]), 0), (212, oracle.board_wire(["a"] * 13, ["a"]), 0),
        ]
        for problem, values, parameter in invalid:
            with self.subTest(problem=problem, values=values[:12]), self.assertRaises(ValueError):
                oracle.validate_input(problem, values, parameter)
        for original in (False, 0, 1, None, "original"):
            with self.subTest(original=original), self.assertRaises(ValueError):
                oracle.validate_output(287, [2, 1, 1], 0, [1], original=original)

    def test_every_generated_case_is_lawful_and_maxima_reach_the_original_bounds(self):
        for problem in oracle.IDS:
            for prefix, generator in (("small", oracle.PROBLEMS[problem]["small"]),
                                      ("maximum", oracle.PROBLEMS[problem]["maximum"])):
                for label, values, parameter in generator():
                    with self.subTest(problem=problem, case=f"{prefix}-{label}"):
                        oracle.validate_input(problem, values, parameter)
        sizes = {problem: [oracle.validate_input(problem, values, parameter)
                           for _, values, parameter in oracle.PROBLEMS[problem]["maximum"]()]
                 for problem in (19, 25, 143, 287, 155, 208, 211, 212)}
        self.assertEqual(max(len(data[0]) for data in sizes[19]), 30)
        self.assertEqual(max(len(data[0]) for data in sizes[25]), 5000)
        self.assertEqual(max(len(data[0]) for data in sizes[143]), 50000)
        self.assertEqual(max(len(data[0]) for data in sizes[287]), 100001)
        self.assertEqual(max(len(data[0]) for data in sizes[155]), 30000)
        self.assertEqual(max(len(data[0]) for data in sizes[208]), 30000)
        self.assertEqual(max(len(text) for data in sizes[208] for _, text in data[0]), 2000)
        self.assertEqual(max(len(data[0]) for data in sizes[211]), 10000)
        self.assertEqual(max(len(text) for data in sizes[211] for _, text in data[0]), 25)
        self.assertEqual(max(len(board) * len(board[0]) for board, _ in sizes[212]), 144)
        self.assertEqual(max(len(found) for _, found in sizes[212]), 30000)
        self.assertEqual(max(len(w) for _, found in sizes[212] for w in found), 10)


class ExpectationTests(unittest.TestCase):
    def test_hand_checked_list_answers(self):
        self.assertEqual(oracle.expected(21, [3, 1, 2, 4, 3, 1, 3, 4], 0), [1, 1, 2, 3, 4, 4])
        self.assertEqual(oracle.expected(21, [0, 1, 0], 0), [0])
        self.assertEqual(oracle.expected(23, [3, 3, 1, 4, 5, 3, 1, 3, 4, 2, 2, 6], 0), [1, 1, 2, 3, 4, 4, 5, 6])
        self.assertEqual(oracle.expected(23, [0], 0), [])
        self.assertEqual(oracle.expected(23, [1, 0], 0), [])
        self.assertEqual(oracle.expected(19, [5, 1, 2, 3, 4, 5], 2), [1, 2, 3, 5])
        self.assertEqual(oracle.expected(19, [1, 1], 1), [])
        self.assertEqual(oracle.expected(19, [2, 1, 2], 1), [1])
        self.assertEqual(oracle.expected(143, [4, 1, 2, 3, 4], 0), [1, 4, 2, 3])
        self.assertEqual(oracle.expected(143, [5, 1, 2, 3, 4, 5], 0), [1, 5, 2, 4, 3])
        self.assertEqual(oracle.expected(25, [5, 1, 2, 3, 4, 5], 2), [2, 1, 4, 3, 5])
        self.assertEqual(oracle.expected(25, [5, 1, 2, 3, 4, 5], 3), [3, 2, 1, 4, 5])
        self.assertEqual(oracle.expected(25, [3, 1, 2, 3], 3), [3, 2, 1])

    def test_hand_checked_duplicate_numbers(self):
        for nums, answer in (([1, 3, 4, 2, 2], 2), ([3, 1, 3, 4, 2], 3), ([3, 3, 3, 3, 3], 3), ([1, 1], 1)):
            self.assertEqual(oracle.expected(287, [len(nums), *nums], 0), [answer])

    def test_hand_checked_design_streams(self):
        self.assertEqual(oracle.expected(155, [7, 0, -2, 0, 0, 0, -3, 3, 1, 2, 3], 0),
                         [None, None, None, -3, None, 0, -2])
        self.assertEqual(oracle.expected(155, [5, 0, 1, 0, 1, 1, 3, 2], 0), [None, None, None, 1, 1])
        apple = words((0, "apple"), (1, "apple"), (1, "app"), (2, "app"), (0, "app"), (1, "app"))
        self.assertEqual(oracle.expected(208, apple, 0), [None, True, False, True, None, True])
        self.assertEqual(oracle.expected(208, words((0, "ab"), (2, "b"), (2, "abc"), (1, "a")), 0),
                         [None, False, False, False])
        bad = words((0, "bad"), (0, "dad"), (0, "mad"), (1, "pad"), (1, "bad"), (1, ".ad"), (1, "b.."))
        self.assertEqual(oracle.expected(211, bad, 0), [None, None, None, False, True, True, True])
        self.assertEqual(oracle.expected(211, words((1, "."), (0, "ab"), (1, "."), (1, ".."), (1, "a..")), 0),
                         [False, None, False, True, False])

    def test_hand_checked_word_search(self):
        example = oracle.board_wire(["oaan", "etae", "ihkr", "iflv"], ["oath", "pea", "eat", "rain"])
        self.assertEqual(oracle.expected(212, example, 0), [tuple(map(ord, "eat")), tuple(map(ord, "oath"))])
        self.assertEqual(oracle.expected(212, oracle.board_wire(["ab", "cd"], ["abcb"]), 0), [])
        reuse = oracle.board_wire(["ab"], ["aba", "ab", "ba"])
        self.assertEqual(oracle.expected(212, reuse, 0), [(97, 98), (98, 97)])


class CompleteResultTests(unittest.TestCase):
    def test_list_answers_require_every_value_in_order(self):
        oracle.validate_output(21, [3, 1, 2, 4, 3, 1, 3, 4], 0, [1, 1, 2, 3, 4, 4])
        for wrong in ([1, 2, 3, 4, 4], [1, 1, 2, 3, 4, 4, 4], [1, 1, 3, 2, 4, 4]):
            with self.subTest(wrong=wrong), self.assertRaises(ValueError):
                oracle.validate_output(21, [3, 1, 2, 4, 3, 1, 3, 4], 0, wrong)
        oracle.validate_output(143, [4, 1, 2, 3, 4], 0, [1, 4, 2, 3])
        for wrong in ([1, 2, 3, 4], [1, 4, 3, 2], [1, 4, 2]):
            with self.subTest(wrong=wrong), self.assertRaises(ValueError):
                oracle.validate_output(143, [4, 1, 2, 3, 4], 0, wrong)
        with self.assertRaises(ValueError):
            oracle.validate_output(25, [5, 1, 2, 3, 4, 5], 2, [2, 1, 4, 3])
        with self.assertRaises(ValueError):
            oracle.validate_output(19, [5, 1, 2, 3, 4, 5], 2, [1, 2, 4, 5])
        with self.assertRaises(ValueError):
            oracle.validate_output(287, [5, 1, 3, 4, 2, 2], 0, [2, 2])

    def test_every_command_result_is_required(self):
        stream = [7, 0, -2, 0, 0, 0, -3, 3, 1, 2, 3]
        correct = [7, 0, 0, 0, 1, -3, 0, 1, 0, 1, -2]
        oracle.validate_output(155, stream, 0, correct)
        for wrong in (correct[:-1], correct + [0], [7, 0, 0, 0, 1, -3, 1, -3, 1, 0, 1, -2],
                      [7, 0, 0, 0, 1, -2, 0, 1, 0, 1, -2]):
            with self.subTest(wrong=wrong), self.assertRaises(ValueError):
                oracle.validate_output(155, stream, 0, wrong)
        apple = words((0, "apple"), (1, "app"), (2, "app"))
        oracle.validate_output(208, apple, 0, [3, 0, 1, 0, 1, 1])
        for wrong in ([3, 0, 1, 1, 1, 1], [2, 1, 0, 1, 1], [3, 0, 1, 0, 1, 1, 0]):
            with self.subTest(wrong=wrong), self.assertRaises(ValueError):
                oracle.validate_output(208, apple, 0, wrong)
        with self.assertRaises(ValueError):
            oracle.validate_output(211, words((0, "a"), (1, ".")), 0, [2, 0, 1, 0])

    def test_found_words_accept_any_order_but_not_duplicates_or_gaps(self):
        example = oracle.board_wire(["oaan", "etae", "ihkr", "iflv"], ["oath", "pea", "eat", "rain"])
        oath, eat = [4, *map(ord, "oath")], [3, *map(ord, "eat")]
        oracle.validate_output(212, example, 0, [2, *oath, *eat])
        oracle.validate_output(212, example, 0, [2, *eat, *oath])
        for wrong in ([1, *oath], [3, *oath, *eat, *eat], [2, *oath, *oath], [2, *oath, *eat, 0],
                      [3, *oath, *eat, 3, *map(ord, "pea")], [2, *oath]):
            with self.subTest(wrong=wrong), self.assertRaises(ValueError):
                oracle.validate_output(212, example, 0, wrong)


class InventoryTests(unittest.TestCase):
    def document(self):
        return json.loads((Path(__file__).resolve().parents[1] /
                           "comparisons/lists-and-tries/cases.json").read_bytes())

    @needs_retained
    def test_inventory_consumes_full_maxima_and_fixed_native_inputs(self):
        rows = oracle.cases(self.document())
        self.assertEqual({row["problem"] for row in rows}, set(oracle.IDS))
        self.assertEqual(set(oracle.IDS), {2, 19, 21, 23, 25, 143, 155, 206, 208, 211, 212, 287})
        self.assertEqual(sum(row["native_diagnostic"] for row in rows), len(oracle.IDS))
        self.assertTrue(all(any(row["name"].startswith(f"maximum-{problem}-") for row in rows)
                            for problem in oracle.IDS))
        for problem in oracle.IDS:
            values, parameter = oracle.PROBLEMS[problem]["native"]
            oracle.expected(problem, values, parameter)

    @needs_retained
    def test_unknown_inventory_fields_and_altered_native_payloads_are_refused(self):
        for mutation in (lambda d: d.update(ignored=True), lambda d: d.update(schema=True),
                         lambda d: d["small_domains"].pop(),
                         lambda d: d["maximum_domains"].remove(212),
                         lambda d: d["native_diagnostics"].pop(),
                         lambda d: d["cases"][0].update(domain="extension"),
                         lambda d: d["cases"][-1]["input"]["values"].append(9)):
            bad = self.document()
            mutation(bad)
            with self.assertRaises(ValueError):
                oracle.cases(bad)


if __name__ == "__main__":
    unittest.main()
