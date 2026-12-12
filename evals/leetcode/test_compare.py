import tempfile
import unittest
from pathlib import Path
from subprocess import CompletedProcess
from types import SimpleNamespace
from unittest.mock import patch

import compare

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


class NativeWizzy(unittest.TestCase):
    def test_only_a_fresh_standalone_binary_contributes_execution_times(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / "comparisons" / "arrays" / "example" / "main.wzi"
            source.parent.mkdir(parents=True)
            source.write_text("fn solve(n: Int) -> Int { n }\n", encoding="utf-8")
            entry = {"name": "example", "family": "arrays", "solver": "solve", "output": "R 42"}
            path = root / "input.txt"
            binary = root / ("example-wzi-native.exe" if compare.os.name == "nt" else "example-wzi-native")

            def run(build, output):
                binary.write_text("stale", encoding="utf-8")
                calls = []

                def timed(command):
                    calls.append(command)
                    if len(calls) == 1:
                        self.assertFalse(binary.exists())
                        self.assertEqual(command, ["wzi", "build", "--offline", "--emit", "exe",
                                                   "--output", binary, source])
                        if build == "ok":
                            binary.write_text("fresh", encoding="utf-8")
                        return CompletedProcess(command, int(build == "failed"), "", "builder"), 25.0
                    self.assertEqual(command, [binary, path])
                    return CompletedProcess(command, 0, output, ""), float(6 - len(calls))

                with patch.object(compare, "SUITE", root), patch.object(compare, "timed", timed):
                    result = compare.run_language(entry, "wzi-native", SimpleNamespace(runs=3), "wzi", path)
                self.assertEqual(result["build_ms"], 25.0)
                return result["ms"], len(calls)

            self.assertEqual(run("ok", "R 42"), (3.0, 4))
            self.assertEqual(run("failed", "R 42"), (None, 1))
            self.assertEqual(run("missing", "R 42"), (None, 1))
            self.assertEqual(run("ok", "R 43"), (None, 2))
