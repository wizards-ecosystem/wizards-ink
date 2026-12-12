import unittest

from compare import matches


class UnorderedRows(unittest.TestCase):
    def test_only_complete_rows_may_trade_places(self):
        problem = {"unordered": True, "output": "R 3 0 2 -1 2 0"}
        self.assertTrue(matches(problem, "R 3 2 -1 2 0 0"))
        for answer in (
            "X 3 0 2 -1 2 0",
            "R 4 0 2 -1 2 0",
            "R 3 0 0 3 -1 2",
            "R 3 0 0 -1",
            "R 3 0 2 2 -1 0",
            "R 2 0 2 -1 2",
            "R 3 0 2 -1 2 0 0",
        ):
            with self.subTest(answer=answer):
                self.assertFalse(matches(problem, answer))
