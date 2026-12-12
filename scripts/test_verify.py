import unittest
from unittest.mock import patch

from verify import VerifyError, require_unfiltered, tests_ran


class VerificationEvidence(unittest.TestCase):
    def test_a_cargo_probe_must_execute_a_test(self):
        ignored = ("running 1 test\ntest probe ... ignored\n"
                   "test result: ok. 0 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out\n")
        passed = ("running 2 tests\ntest a ... ok\ntest b ... ok\n"
                  "test result: \x1b[32mok\x1b[0m. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n")
        self.assertEqual(tests_ran(ignored), 0)
        self.assertEqual(tests_ran(ignored + passed), 2)
        self.assertEqual(tests_ran("test custom ... ok\n"), 1)
        self.assertEqual(tests_ran("running 0 tests\n"), 0)

    def test_filters_and_blessing_are_refused(self):
        with patch.dict("os.environ", {}, clear=True):
            require_unfiltered()
            for name in ("WIZZY_CASES", "WIZZY_COMPILER", "WIZZY_BLESS"):
                with self.subTest(name=name), patch.dict("os.environ", {name: ""}):
                    with self.assertRaisesRegex(VerifyError, name):
                        require_unfiltered()
