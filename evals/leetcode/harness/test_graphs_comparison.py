"""WZAUDIT: original graph domains, transports and complete result relations."""

import json
from pathlib import Path
import unittest

import graph_oracles as oracle
from retained import needs_retained

X, O = ord("X"), ord("O")


def ladder(begin, end, words):
    return oracle.ladder_wire(begin, end, words)


def tickets(*pairs):
    return oracle.ticket_wire([tuple(pair.split("-")) for pair in pairs])


class TransportTests(unittest.TestCase):
    def test_grid_framing_is_exact(self):
        self.assertEqual(oracle.validate_input(695, [2, 2, 1, 0, 0, 1], 0), ([[1, 0], [0, 1]],))
        for wrong in ([], [2], [2, 2, 1, 0, 0], [2, 2, 1, 0, 0, 1, 1], [-1, -1, 1], [0, 0], [1, 0]):
            with self.subTest(wrong=wrong), self.assertRaises(ValueError):
                oracle.validate_input(695, wrong, 0)

    def test_edge_and_flight_framing_is_exact(self):
        self.assertEqual(oracle.validate_input(684, [3, 1, 2, 1, 3, 2, 3], 0), ([(1, 2), (1, 3), (2, 3)],))
        for wrong in ([], [3, 1, 2, 1, 3, 2], [3, 1, 2, 1, 3, 2, 3, 4], [-1]):
            with self.subTest(wrong=wrong), self.assertRaises(ValueError):
                oracle.validate_input(684, wrong, 0)
        for wrong in ([3, 0, 2], [3, 0, 2, 1, 0, 1], [3, 0, 2, 1, 0, 1, 5, 9]):
            with self.subTest(wrong=wrong), self.assertRaises(ValueError):
                oracle.validate_input(787, wrong, 1)

    def test_strings_are_counted_code_points(self):
        wire = ladder("hit", "hot", ["hot"])
        self.assertEqual(wire, [3, 104, 105, 116, 3, 104, 111, 116, 1, 3, 104, 111, 116])
        self.assertEqual(oracle.validate_input(127, wire, 0), ("hit", "hot", ["hot"]))
        for wrong in (wire[:-1], wire + [0], [3, 104, 105], [1, 55296, 1, 97, 1, 1, 97]):
            with self.subTest(wrong=wrong), self.assertRaises(ValueError):
                oracle.validate_input(127, wrong, 0)
        self.assertEqual(oracle.validate_input(332, tickets("JFK-SFO"), 0), ([("JFK", "SFO")],))
        for wrong in (tickets("JFK-SFO")[:-1], tickets("JFK-SFO") + [65], [2, *tickets("JFK-SFO")[1:]]):
            with self.subTest(wrong=wrong), self.assertRaises(ValueError):
                oracle.validate_input(332, wrong, 0)

    def test_unused_parameters_must_be_zero(self):
        for problem, values in ((695, [1, 1, 1]), (684, [3, 1, 2, 1, 3, 2, 3]), (127, ladder("a", "b", ["b"]))):
            with self.subTest(problem=problem), self.assertRaises(ValueError):
                oracle.validate_input(problem, values, 1)


class AdmissionTests(unittest.TestCase):
    def test_out_of_domain_inputs_are_refused(self):
        wide = [1, 51, *[1] * 51]
        invalid = [
            (695, wide, 0), (695, [1, 1, 2], 0),
            (994, [1, 1, 3], 0), (994, [1, 11, *[1] * 11], 0),
            (684, [3, 2, 1, 1, 3, 2, 3], 0), (684, [3, 1, 2, 1, 2, 2, 3], 0),
            (684, [2, 1, 2, 1, 2], 0), (684, [5, 1, 2, 1, 3, 1, 4, 2, 3, 2, 4], 0),
            (684, [4, 1, 2, 1, 3, 2, 3, 3, 5], 0),
            (210, [1, 0, 0], 2), (210, [2, 1, 0, 1, 0], 2), (210, [0], 0), (210, [0], 2001),
            (210, [1, 2, 0], 2),
            (787, [3, 0, 2, 2, 0, 1, 5, 1, 0, 5], 1), (787, [3, 0, 2, 1, 0, 1, 0], 1),
            (787, [3, 0, 2, 1, 0, 1, 10001], 1), (787, [3, 0, 2, 0], 3), (787, [3, 1, 1, 0], 0),
            (787, [101, 0, 1, 0], 0),
            (1584, [2, 0, 0, 0, 0], 0), (1584, [1, 1000001, 0], 0), (1584, [0], 0),
            (1584, [1001, *[v for i in range(1001) for v in (i, 0)]], 0),
            (778, [2, 2, 0, 1, 2, 2], 0), (778, [1, 2, 0, 1], 0), (778, [1, 1, 1], 0),
            (417, [1, 1, 100001], 0), (417, [1, 201, *[0] * 201], 0), (417, [1, 1, -1], 0),
            (130, [1, 2, X, 65], 0), (130, [201, 1, *[X] * 201], 0),
            (127, ladder("a", "a", ["a"]), 0), (127, ladder("ab", "c", ["c"]), 0),
            (127, ladder("a", "b", ["b", "b"]), 0), (127, ladder("a", "B", ["B"]), 0),
            (127, ladder("a", "b", ["bc"]), 0), (127, ladder("a", "b", []), 0),
            (127, ladder("abcdefghijk", "abcdefghijz", ["abcdefghijz"]), 0),
            (332, tickets("SFO-JFK"), 0), (332, tickets("JFK-JFK"), 0), (332, tickets("JFK-sfo"), 0),
            (332, tickets("JFK-AAA", "JFK-BBB"), 0), (332, tickets(*["JFK-AAA", "AAA-JFK"] * 150, "JFK-AAA"), 0),
            (332, [0], 0),
        ]
        for problem, values, parameter in invalid:
            with self.subTest(problem=problem, values=values[:12], parameter=parameter), self.assertRaises(ValueError):
                oracle.validate_input(problem, values, parameter)
        for original in (False, 0, 1, None, "original"):
            with self.subTest(original=original), self.assertRaises(ValueError):
                oracle.validate_output(695, [1, 1, 1], 0, [1], original=original)

    def test_every_generated_case_is_lawful(self):
        for problem in oracle.IDS:
            for generate in (oracle.PROBLEMS[problem]["small"], oracle.PROBLEMS[problem]["maximum"]):
                for label, values, parameter in generate():
                    with self.subTest(problem=problem, label=label):
                        oracle.validate_input(problem, values, parameter)

    def test_maximum_domains_reach_the_original_bounds(self):
        def largest(problem, measure):
            return max(measure(oracle.validate_input(problem, values, parameter), parameter)
                       for _, values, parameter in oracle.PROBLEMS[problem]["maximum"]())

        self.assertEqual(largest(695, lambda d, p: len(d[0]) * len(d[0][0])), 2500)
        self.assertEqual(largest(994, lambda d, p: len(d[0]) * len(d[0][0])), 100)
        self.assertEqual(largest(684, lambda d, p: len(d[0])), 1000)
        self.assertEqual(largest(210, lambda d, p: p), 2000)
        self.assertEqual(largest(787, lambda d, p: len(d[3])), 4950)
        self.assertEqual(largest(787, lambda d, p: max(price for _, _, price in d[3])), 10000)
        self.assertEqual(largest(1584, lambda d, p: len(d[0])), 1000)
        self.assertEqual(largest(1584, lambda d, p: max(abs(v) for point in d[0] for v in point)), 10 ** 6)
        self.assertEqual(largest(778, lambda d, p: len(d[0])), 50)
        self.assertEqual(largest(417, lambda d, p: len(d[0]) * len(d[0][0])), 40000)
        self.assertEqual(largest(417, lambda d, p: max(map(max, d[0]))), 10 ** 5)
        self.assertEqual(largest(130, lambda d, p: len(d[0]) * len(d[0][0])), 40000)
        self.assertEqual(largest(127, lambda d, p: len(d[2])), 5000)
        self.assertEqual(largest(127, lambda d, p: len(d[0])), 10)
        self.assertEqual(largest(332, lambda d, p: len(d[0])), 300)


class ExpectationTests(unittest.TestCase):
    def test_hand_checked_answers(self):
        first_island = [[0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0], [0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 0, 0, 0],
                        [0, 1, 1, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0], [0, 1, 0, 0, 1, 1, 0, 0, 1, 0, 1, 0, 0],
                        [0, 1, 0, 0, 1, 1, 0, 0, 1, 1, 1, 0, 0], [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0],
                        [0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 0, 0, 0], [0, 0, 0, 0, 0, 0, 0, 1, 1, 0, 0, 0, 0]]
        self.assertEqual(oracle.expected(695, oracle.grid_wire(first_island), 0), 6)
        self.assertEqual(oracle.expected(695, [1, 8, *[0] * 8], 0), 0)
        self.assertEqual(oracle.expected(994, oracle.grid_wire([[2, 1, 1], [1, 1, 0], [0, 1, 1]]), 0), 4)
        self.assertEqual(oracle.expected(994, oracle.grid_wire([[2, 1, 1], [0, 1, 1], [1, 0, 1]]), 0), -1)
        self.assertEqual(oracle.expected(994, [1, 2, 0, 2], 0), 0)
        self.assertEqual(oracle.expected(684, [5, 1, 2, 2, 3, 3, 4, 1, 4, 1, 5], 0), [1, 4])
        self.assertEqual(oracle.expected(684, [3, 1, 2, 1, 3, 2, 3], 0), [2, 3])
        self.assertEqual(oracle.expected(684, [3, 2, 3, 1, 3, 1, 2], 0), [1, 2])
        self.assertTrue(oracle.expected(210, [4, 1, 0, 2, 0, 3, 1, 3, 2], 4))
        self.assertFalse(oracle.expected(210, [2, 1, 0, 0, 1], 2))
        flights = [5, 0, 1, 100, 1, 2, 100, 2, 0, 100, 1, 3, 600, 2, 3, 200]
        self.assertEqual(oracle.expected(787, [4, 0, 3, *flights], 1), 700)
        self.assertEqual(oracle.expected(787, [3, 0, 2, 3, 0, 1, 100, 1, 2, 100, 0, 2, 500], 0), 500)
        self.assertEqual(oracle.expected(787, [2, 0, 1, 0], 0), -1)
        self.assertEqual(oracle.expected(1584, [5, 0, 0, 2, 2, 3, 10, 5, 2, 7, 0], 0), 20)
        self.assertEqual(oracle.expected(1584, [3, 3, 12, -2, 5, -4, 1], 0), 18)
        self.assertEqual(oracle.expected(1584, [1, 7, 7], 0), 0)
        second = [[0, 1, 2, 3, 4], [24, 23, 22, 21, 5], [12, 13, 14, 15, 16], [11, 17, 18, 19, 20], [10, 9, 8, 7, 6]]
        self.assertEqual(oracle.expected(778, oracle.grid_wire(second), 0), 16)
        self.assertEqual(oracle.expected(778, [2, 2, 0, 2, 1, 3], 0), 3)
        heights = [[1, 2, 2, 3, 5], [3, 2, 3, 4, 4], [2, 4, 5, 3, 1], [6, 7, 1, 4, 5], [5, 1, 1, 2, 4]]
        self.assertEqual(oracle.expected(417, oracle.grid_wire(heights), 0),
                         {(0, 4), (1, 3), (1, 4), (2, 2), (3, 0), (3, 1), (4, 0)})
        board = [[X, X, X, X], [X, O, O, X], [X, X, O, X], [X, O, X, X]]
        self.assertEqual(oracle.expected(130, oracle.grid_wire(board), 0),
                         oracle.grid_wire([[X] * 4, [X] * 4, [X] * 4, [X, O, X, X]]))
        words = ["hot", "dot", "dog", "lot", "log", "cog"]
        self.assertEqual(oracle.expected(127, ladder("hit", "cog", words), 0), 5)
        self.assertEqual(oracle.expected(127, ladder("hit", "cog", words[:-1]), 0), 0)
        self.assertEqual(oracle.expected(127, ladder("a", "c", ["a", "b", "c"]), 0), 2)
        route = oracle.expected(332, tickets("JFK-SFO", "JFK-ATL", "SFO-ATL", "ATL-JFK", "ATL-SFO"), 0)
        self.assertEqual(route, [6, *[ord(c) for c in "JFKATLJFKSFOATLSFO"]])
        route = oracle.expected(332, tickets("JFK-KUL", "JFK-NRT", "NRT-JFK"), 0)
        self.assertEqual(route, [4, *[ord(c) for c in "JFKNRTJFKKUL"]])


class OutputRelationTests(unittest.TestCase):
    def test_scalar_and_exact_answers_refuse_any_other_output(self):
        oracle.validate_output(695, [2, 3, 1, 1, 0, 0, 1, 1], 0, [4])
        oracle.validate_output(684, [3, 1, 2, 1, 3, 2, 3], 0, [2, 3])
        oracle.validate_output(787, [3, 0, 2, 3, 0, 1, 100, 1, 2, 100, 0, 2, 500], 1, [200])
        cases = [
            (695, [2, 3, 1, 1, 0, 0, 1, 1], 0, ([3], [4, 0], [])),
            (994, [1, 2, 2, 1], 0, ([0], [-1], [1, 1])),
            (684, [3, 1, 2, 1, 3, 2, 3], 0, ([3, 2], [1, 3], [2, 3, 0], [2])),
            (787, [2, 0, 1, 0], 0, ([0], [], [-1, -1])),
            (1584, [2, 0, 0, 1, 1], 0, ([1], [2, 0])),
            (778, [2, 2, 0, 2, 1, 3], 0, ([2], [3, 3])),
            (127, ladder("a", "c", ["a", "b", "c"]), 0, ([3], [0], [2, 2])),
        ]
        for problem, values, parameter, outputs in cases:
            for wrong in outputs:
                with self.subTest(problem=problem, wrong=wrong), self.assertRaises(ValueError):
                    oracle.validate_output(problem, values, parameter, wrong)

    def test_course_orders_check_the_whole_relation(self):
        prerequisites = [4, 1, 0, 2, 0, 3, 1, 3, 2]
        for order in ([0, 1, 2, 3], [0, 2, 1, 3]):
            oracle.validate_output(210, prerequisites, 4, order)
        for wrong in ([1, 0, 2, 3], [0, 1, 2], [0, 1, 2, 3, 3], [0, 1, 1, 3], [0, 1, 2, 4], [], [3, 2, 1, 0]):
            with self.subTest(wrong=wrong), self.assertRaises(ValueError):
                oracle.validate_output(210, prerequisites, 4, wrong)
        oracle.validate_output(210, [2, 1, 0, 0, 1], 2, [])
        for wrong in ([0, 1], [1, 0], [0]):
            with self.subTest(wrong=wrong), self.assertRaises(ValueError):
                oracle.validate_output(210, [2, 1, 0, 0, 1], 2, wrong)
        oracle.validate_output(210, [0], 3, [2, 0, 1])

    def test_cell_sets_accept_any_order_but_no_omission_or_duplicate(self):
        wire = oracle.grid_wire([[1, 2], [4, 3]])
        oracle.validate_output(417, wire, 0, [3, 0, 1, 1, 0, 1, 1])
        oracle.validate_output(417, wire, 0, [3, 1, 1, 1, 0, 0, 1])
        for wrong in ([2, 0, 1, 1, 0], [3, 0, 1, 1, 0, 1, 0], [3, 0, 1, 0, 1, 1, 1], [4, 0, 1, 1, 0, 1, 1, 0, 0],
                      [3, 0, 1, 1, 0, 1, 1, 9], []):
            with self.subTest(wrong=wrong), self.assertRaises(ValueError):
                oracle.validate_output(417, wire, 0, wrong)

    def test_boards_and_itineraries_are_compared_completely(self):
        board = oracle.grid_wire([[X, X, X], [X, O, X], [X, X, X]])
        oracle.validate_output(130, board, 0, oracle.grid_wire([[X] * 3] * 3))
        for wrong in (board, oracle.grid_wire([[X] * 3] * 3)[:-1], [3, 3]):
            with self.subTest(wrong=wrong[:6]), self.assertRaises(ValueError):
                oracle.validate_output(130, board, 0, wrong)
        trap = tickets("JFK-KUL", "JFK-NRT", "NRT-JFK")
        oracle.validate_output(332, trap, 0, [4, *[ord(c) for c in "JFKNRTJFKKUL"]])
        for wrong in ([4, *[ord(c) for c in "JFKKULJFKNRT"]], [3, *[ord(c) for c in "JFKNRTJFK"]],
                      [4, *[ord(c) for c in "JFKNRTJFKKUL"]][:-1]):
            with self.subTest(wrong=wrong[:5]), self.assertRaises(ValueError):
                oracle.validate_output(332, trap, 0, wrong)


class InventoryTests(unittest.TestCase):
    def document(self):
        return json.loads((Path(__file__).resolve().parents[1] / "comparisons/graphs/cases.json").read_bytes())

    @needs_retained
    def test_inventory_consumes_full_maxima_and_fixed_native_inputs(self):
        rows = oracle.cases(self.document())
        self.assertEqual({row["problem"] for row in rows}, set(oracle.IDS))
        self.assertEqual(sum(row["native_diagnostic"] for row in rows), 11)
        self.assertTrue(all(any(row["name"].startswith(f"maximum-{problem}-") for row in rows)
                            for problem in oracle.IDS))
        self.assertTrue(all(100 <= sum(row["problem"] == problem for row in rows) <= 500 for problem in oracle.IDS))

    @needs_retained
    def test_unknown_inventory_fields_and_altered_native_payloads_are_refused(self):
        for mutation in (lambda d: d.update(ignored=True), lambda d: d.update(schema=True),
                         lambda d: d["small_domains"].pop(), lambda d: d["maximum_domains"].append(1),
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
