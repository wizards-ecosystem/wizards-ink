"""WZAUDIT: original binary-tree domains and complete result relations."""

import json
from pathlib import Path
import unittest

import tree_oracles as oracle
from comparison_inputs import tree_wire
from retained import needs_retained


def wire(*trees):
    return [value for nodes in trees for value in tree_wire(nodes)]


def leaf(value):
    return [[value, None, None]]


def path_edges(nodes):
    """Every pair of nodes with the nodes on the path between them, by climbing parents."""
    parent, depth = oracle.parents(nodes), [0] * len(nodes)
    for index in oracle.order(nodes):
        if parent[index] is not None:
            depth[index] = depth[parent[index]] + 1
    for a in range(len(nodes)):
        for b in range(a, len(nodes)):
            x, y, on_path = a, b, []
            while x != y:
                if depth[x] >= depth[y]:
                    on_path.append(x)
                    x = parent[x]
                else:
                    on_path.append(y)
                    y = parent[y]
            yield a, b, on_path + [x]


class TransportTests(unittest.TestCase):
    def test_tree_framing_is_strict(self):
        for wrong in ([1, 0], [2, 1, 7, 0], [2, 0, 1, 7], [2, 1, 7, 3], [1, 1], [1, 1, 7, 8], [], [-1]):
            with self.subTest(wrong=wrong), self.assertRaises(ValueError):
                oracle.validate_input(226, wrong, 0)

    def test_compound_payloads_refuse_missing_and_trailing_values(self):
        invalid = [
            (572, wire(leaf(1)), 0), (572, wire(leaf(1), leaf(1)) + [0], 0),
            (235, wire([[2, 1, None], [1, None, None]]) + [2], 0),
            (235, wire([[2, 1, None], [1, None, None]]) + [2, 1, 0], 0),
            (105, [1, 5, 1, 5, 0], 0), (105, [2, 1, 2], 0),
        ]
        for problem, values, parameter in invalid:
            with self.subTest(problem=problem, values=values), self.assertRaises(ValueError):
                oracle.validate_input(problem, values, parameter)

    def test_only_kth_smallest_uses_the_parameter(self):
        for problem in (226, 199, 543, 110, 572, 235, 1448, 105, 124, 297):
            self.assertFalse(oracle.PROBLEMS[problem].get("uses_parameter"))
        with self.assertRaises(ValueError):
            oracle.validate_input(543, [1, 1, 7], 1)
        self.assertEqual(oracle.expected(230, wire([[2, 1, 2], [1, None, None], [3, None, None]]), 3), 3)


class AdmissionTests(unittest.TestCase):
    def test_sizes_and_value_ranges_are_refused(self):
        invalid = [
            (226, wire(leaf(101)), 0), (226, wire(oracle.chain(101, oracle.left)), 0),
            (199, wire(leaf(-101)), 0), (199, wire(oracle.complete(101)), 0),
            (543, [0], 0), (543, wire(leaf(101)), 0),
            (110, wire(leaf(10001)), 0), (110, wire(oracle.chain(5001, oracle.right)), 0),
            (572, wire([], leaf(1)), 0), (572, wire(leaf(1), []), 0),
            (572, wire(leaf(1), oracle.chain(1001, oracle.right)), 0),
            (572, wire(leaf(-10001), leaf(1)), 0),
            (1448, [0], 0), (1448, wire(leaf(10001)), 0),
            (124, [0], 0), (124, wire(leaf(-1001)), 0), (124, wire(oracle.chain(30001, oracle.left)), 0),
            (297, wire(leaf(1001)), 0), (297, wire(oracle.complete(10001)), 0),
        ]
        for problem, values, parameter in invalid:
            with self.subTest(problem=problem, values=values[:8]), self.assertRaises(ValueError):
                oracle.validate_input(problem, values, parameter)
        for problem in (226, 199, 110, 297):
            self.assertEqual(oracle.validate_input(problem, [0], 0), ([],))

    def test_search_tree_promises_are_refused_when_broken(self):
        bst = [[2, 1, 2], [1, None, None], [3, None, None]]
        unordered = [[2, 1, 2], [3, None, None], [1, None, None]]
        duplicate = [[2, 1, None], [2, None, None]]
        grandchild = [[5, 1, None], [3, None, 2], [6, None, None]]
        for nodes, k in ((unordered, 1), (duplicate, 1), (grandchild, 1), (bst, 0), (bst, 4),
                         ([[10001, None, None]], 1), ([[-1, None, None]], 1)):
            with self.subTest(nodes=nodes, k=k), self.assertRaises(ValueError):
                oracle.validate_input(230, wire(nodes), k)
        for nodes, p, q in ((bst, 1, 1), (bst, 1, 4), (unordered, 1, 3), (duplicate, 2, 2),
                            (leaf(1), 1, 1), ([[10**9 + 1, 1, None], [0, None, None]], 0, 10**9 + 1)):
            with self.subTest(nodes=nodes, p=p, q=q), self.assertRaises(ValueError):
                oracle.validate_input(235, [*wire(nodes), p, q], 0)

    def test_traversals_must_describe_one_tree_of_unique_values(self):
        for pre, ino in (([1, 2, 3], [3, 1, 2]), ([1, 1], [1, 1]), ([1, 2], [2]), ([], []),
                         ([3001], [3001]), ([1, 2], [1, 3])):
            with self.subTest(pre=pre, ino=ino), self.assertRaises(ValueError):
                oracle.validate_input(105, [len(pre), *pre, len(ino), *ino], 0)
        oracle.validate_input(105, [3, 1, 2, 3, 3, 1, 3, 2], 0)

    def test_every_generated_case_is_lawful_and_maxima_reach_the_original_sizes(self):
        largest = {226: 100, 199: 100, 543: 10000, 110: 5000, 572: 2000, 230: 10000,
                   235: 100000, 1448: 100000, 124: 30000, 297: 10000}
        for problem, size in largest.items():
            with self.subTest(problem=problem):
                sizes = [len(oracle.validate_input(problem, numbers, parameter)[0])
                         for _, numbers, parameter in oracle.PROBLEMS[problem]["maximum"]()]
                self.assertEqual(max(sizes), size)
        sizes = [len(oracle.validate_input(105, numbers, parameter)[0])
                 for _, numbers, parameter in oracle.PROBLEMS[105]["maximum"]()]
        self.assertEqual(set(sizes), {3000})
        subs = [len(oracle.validate_input(572, numbers, parameter)[1])
                for _, numbers, parameter in oracle.PROBLEMS[572]["maximum"]()]
        self.assertEqual(max(subs), 1000)


class ExpectationTests(unittest.TestCase):
    def test_invert_mirrors_every_level(self):
        nodes = [[4, 1, 2], [2, 3, 4], [7, 5, 6], [1, None, None], [3, None, None], [6, None, None], [9, None, None]]
        self.assertEqual(tree_wire(oracle.expected(226, wire(nodes), 0)),
                         [7, 1, 4, 1, 7, 1, 2, 1, 9, 1, 6, 1, 3, 1, 1])
        self.assertEqual(tree_wire(oracle.expected(226, [0], 0)), [0])

    def test_right_side_view_sees_a_deeper_left_subtree(self):
        nodes = [[1, 1, 2], [2, 3, None], [3, None, None], [4, None, None]]
        self.assertEqual(oracle.expected(199, wire(nodes), 0), [1, 3, 4])
        self.assertEqual(oracle.expected(199, [0], 0), [])

    def test_right_side_view_is_the_last_node_of_each_level(self):
        for label, numbers, parameter in oracle.small_199():
            nodes, = oracle.validate_input(199, numbers, parameter)
            level, view = ([0] if nodes else []), []
            while level:
                view.append(nodes[level[-1]][0])
                level = [c for i in level for c in nodes[i][1:] if c is not None]
            self.assertEqual(oracle.expected(199, numbers, parameter), view, label)

    def test_diameter_matches_every_pair_of_nodes(self):
        self.assertEqual(oracle.expected(543, [5, 1, 1, 1, 2, 1, 3, 1, 4, 1, 5], 0), 3)
        self.assertEqual(oracle.expected(543, wire(leaf(5)), 0), 0)
        for label, numbers, parameter in oracle.small_543():
            nodes, = oracle.validate_input(543, numbers, parameter)
            longest = max(len(on_path) - 1 for _, _, on_path in path_edges(nodes))
            self.assertEqual(oracle.expected(543, numbers, parameter), longest, label)

    def test_balance_matches_the_top_down_definition(self):
        self.assertTrue(oracle.expected(110, [7, 1, 3, 1, 9, 1, 20, 0, 0, 1, 15, 1, 7], 0))
        unbalanced = [[1, 1, 2], [2, 3, 4], [2, None, None], [3, 5, 6], [3, None, None],
                      [4, None, None], [4, None, None]]
        self.assertFalse(oracle.expected(110, wire(unbalanced), 0))
        self.assertTrue(oracle.expected(110, [0], 0))

        def height(nodes, index):
            if index is None:
                return 0
            return 1 + max(height(nodes, nodes[index][1]), height(nodes, nodes[index][2]))

        for label, numbers, parameter in oracle.small_110():
            nodes, = oracle.validate_input(110, numbers, parameter)
            balanced = all(abs(height(nodes, a) - height(nodes, b)) <= 1 for _, a, b in nodes)
            self.assertEqual(oracle.expected(110, numbers, parameter), balanced, label)

    def test_subtree_needs_equal_structure_and_values_to_the_leaves(self):
        root = [[3, 1, 2], [4, 3, 4], [5, None, None], [1, None, None], [2, None, None]]
        sub = [[4, 1, 2], [1, None, None], [2, None, None]]
        self.assertTrue(oracle.expected(572, wire(root, sub), 0))
        deeper = [[3, 1, 2], [4, 3, 4], [5, None, None], [1, None, None], [2, 5, None], [0, None, None]]
        self.assertFalse(oracle.expected(572, wire(deeper, sub), 0))
        self.assertFalse(oracle.expected(572, wire([[1, 1, None], [1, None, None]], [[1, None, 1], [1, None, None]]), 0))

    def test_kth_smallest_and_ancestor_follow_the_examples(self):
        self.assertEqual(oracle.expected(230, [5, 1, 3, 1, 1, 1, 4, 0, 1, 2], 1), 1)
        nodes = [[6, 1, 2], [2, 3, 4], [8, 5, 6], [0, None, None], [4, 7, 8], [7, None, None],
                 [9, None, None], [3, None, None], [5, None, None]]
        self.assertEqual(oracle.expected(235, [*wire(nodes), 2, 8], 0), 6)
        self.assertEqual(oracle.expected(235, [*wire(nodes), 2, 4], 0), 2)
        self.assertEqual(oracle.expected(235, [*wire(nodes), 5, 3], 0), 4)

    def test_good_nodes_follow_the_examples_and_climbing(self):
        self.assertEqual(oracle.expected(1448, [7, 1, 3, 1, 1, 1, 4, 1, 3, 0, 1, 1, 1, 5], 0), 4)
        self.assertEqual(oracle.expected(1448, wire([[3, 1, None], [3, 2, 3], [4, None, None], [2, None, None]]), 0), 3)
        for label, numbers, parameter in oracle.small_1448():
            nodes, = oracle.validate_input(1448, numbers, parameter)
            parent, good = oracle.parents(nodes), 0
            for index, (value, _, _) in enumerate(nodes):
                at = parent[index]
                while at is not None and nodes[at][0] <= value:
                    at = parent[at]
                good += at is None
            self.assertEqual(oracle.expected(1448, numbers, parameter), good, label)

    def test_construction_restores_the_example_tree(self):
        built = oracle.expected(105, [5, 3, 9, 20, 15, 7, 5, 9, 3, 15, 20, 7], 0)
        self.assertEqual(tree_wire(built), [7, 1, 3, 1, 9, 1, 20, 0, 0, 1, 15, 1, 7])
        for label, numbers, parameter in oracle.small_105():
            pre, ino = oracle.validate_input(105, numbers, parameter)
            self.assertEqual(oracle.traversals(oracle.expected(105, numbers, parameter)), (pre, ino), label)

    def test_path_sum_matches_every_pair_of_end_nodes(self):
        self.assertEqual(oracle.expected(124, [3, 1, 1, 1, 2, 1, 3], 0), 6)
        self.assertEqual(oracle.expected(124, [7, 1, -10, 1, 9, 1, 20, 0, 0, 1, 15, 1, 7], 0), 42)
        self.assertEqual(oracle.expected(124, wire([[-3, 1, 2], [-1, None, None], [-2, None, None]]), 0), -1)
        for label, numbers, parameter in oracle.small_124():
            nodes, = oracle.validate_input(124, numbers, parameter)
            if len(nodes) > 60:
                continue
            best = max(sum(nodes[i][0] for i in on_path) for _, _, on_path in path_edges(nodes))
            self.assertEqual(oracle.expected(124, numbers, parameter), best, label)

    def test_codec_round_trip_is_the_input_tree(self):
        numbers = [7, 1, 1, 1, 2, 1, 3, 0, 0, 1, 4, 1, 5]
        self.assertEqual(tree_wire(oracle.expected(297, numbers, 0)), numbers)
        self.assertEqual(tree_wire(oracle.expected(297, [0], 0)), [0])


class OutputTests(unittest.TestCase):
    def refused(self, problem, numbers, parameter, outputs):
        for wrong in outputs:
            with self.subTest(problem=problem, wrong=wrong), self.assertRaises(ValueError):
                oracle.validate_output(problem, numbers, parameter, wrong)

    def test_tree_answers_must_match_every_slot(self):
        source = wire([[1, 1, None], [2, None, None]])
        oracle.validate_output(226, source, 0, [3, 1, 1, 0, 1, 2])
        self.refused(226, source, 0, ([2, 1, 1, 1, 2], [3, 1, 1, 0, 1, 3], [3, 1, 1, 0, 1, 2, 0], [1, 1, 1]))
        oracle.validate_output(297, source, 0, source)
        self.refused(297, source, 0, ([3, 1, 1, 0, 1, 2], [2, 1, 2, 1, 1], [0]))
        pre_in = [3, 1, 2, 3, 3, 2, 1, 3]
        oracle.validate_output(105, pre_in, 0, [3, 1, 1, 1, 2, 1, 3])
        self.refused(105, pre_in, 0, ([3, 1, 1, 1, 3, 1, 2], [4, 1, 1, 1, 2, 0, 1, 3], [1, 1, 1]))

    def test_list_and_scalar_answers_are_complete_and_exact(self):
        source = wire([[1, 1, 2], [2, None, None], [3, None, None]])
        oracle.validate_output(199, source, 0, [1, 3])
        self.refused(199, source, 0, ([1, 2], [1], [1, 3, 2], [3, 1]))
        oracle.validate_output(543, source, 0, [2])
        self.refused(543, source, 0, ([3], [1], [2, 0], []))
        oracle.validate_output(110, source, 0, [1])
        self.refused(110, source, 0, ([0], [2], [True]))
        three = [[1, 1, 2], [2, None, None], [3, None, None]]
        oracle.validate_output(572, wire(three, leaf(3)), 0, [1])
        self.refused(572, wire(three, leaf(4)), 0, ([1], [-1], []))
        bst = wire([[2, 1, 2], [1, None, None], [3, None, None]])
        oracle.validate_output(230, bst, 2, [2])
        self.refused(230, bst, 2, ([1], [3], [2, 2]))
        oracle.validate_output(235, [*bst, 1, 3], 0, [2])
        self.refused(235, [*bst, 1, 3], 0, ([1], [3], []))
        oracle.validate_output(1448, source, 0, [3])
        self.refused(1448, source, 0, ([2], [1], [3, 0]))
        oracle.validate_output(124, source, 0, [6])
        self.refused(124, source, 0, ([5], [4], [6, 0]))


class InventoryTests(unittest.TestCase):
    def document(self):
        return json.loads((Path(__file__).resolve().parents[1] / "comparisons/trees/cases.json").read_bytes())

    @needs_retained
    def test_inventory_consumes_every_maximum_and_the_frozen_native_inputs(self):
        rows = oracle.cases(self.document())
        self.assertEqual({row["problem"] for row in rows}, set(oracle.IDS))
        self.assertEqual(oracle.IDS, (105, 110, 124, 199, 226, 230, 235, 297, 543, 572, 1448))
        self.assertEqual(sum(row["native_diagnostic"] for row in rows), len(oracle.IDS))
        for problem in oracle.IDS:
            with self.subTest(problem=problem):
                self.assertTrue(any(row["name"].startswith(f"maximum-{problem}-") for row in rows))
                self.assertGreaterEqual(sum(row["name"].startswith(f"small-{problem}-") for row in rows), 100)

    @needs_retained
    def test_unknown_fields_and_altered_native_payloads_are_refused(self):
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
