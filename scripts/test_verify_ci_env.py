import contextlib
import io
import os
import unittest
from unittest.mock import patch

import verify


class CiTestEnvironment(unittest.TestCase):
    def invoke(self, argv, env):
        stderr = io.StringIO()
        with (
            patch.dict(os.environ, env, clear=True),
            patch.object(verify, "execute", return_value=0) as dispatch,
            contextlib.redirect_stderr(stderr),
            contextlib.redirect_stdout(io.StringIO()),
        ):
            code = verify.main(["ci", *argv])
            return code, dispatch.call_count, stderr.getvalue()

    def test_ci_never_dispatches_filtered_test_jobs(self):
        for job in ("test", "rehearsal-level"):
            for name in ("WIZZY_CASES", "WIZZY_COMPILER", "WIZZY_BLESS"):
                for value in ("", "x"):
                    with self.subTest(job=job, name=name, value=value):
                        code, calls, error = self.invoke(["--job", job], {name: value})
                        self.assertEqual((code, calls), (2, 0))
                        self.assertIn(f"{name} is set", error)

    def test_unfiltered_tests_and_non_test_jobs_still_dispatch(self):
        self.assertEqual(self.invoke(["--job", "test"], {}), (0, 1, ""))
        self.assertEqual(self.invoke(["--job", "format"], {"WIZZY_CASES": "x"}), (0, 1, ""))

    def test_dry_plan_does_not_dispatch(self):
        self.assertEqual(self.invoke(["--job", "test", "--dry"], {"WIZZY_CASES": "x"}), (0, 0, ""))


if __name__ == "__main__":
    unittest.main()
