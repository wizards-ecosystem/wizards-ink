"""Pin the checkout binding at the retained-generation command boundary."""

from contextlib import redirect_stderr
from io import StringIO
from subprocess import CalledProcessError
from unittest import TestCase, main
from unittest.mock import patch

import bootstrap_artifacts
import verify


class RetainedGenerations(TestCase):
    def test_requires_the_same_clean_source_before_running_compilers(self):
        clean = {"revision": "a" * 40, "tree": "b" * 40, "sha256": "c" * 64, "dirty": False}
        dirty = {**clean, "dirty": True}
        unreadable = CalledProcessError(1, "git")
        cases = (
            ("same source", clean, clean, None),
            ("other revision", clean, {**clean, "revision": "d" * 40}, "does not match"),
            ("other tree", clean, {**clean, "tree": "e" * 40}, "does not match"),
            ("changed archive", clean, {**clean, "sha256": "f" * 64}, "does not match"),
            ("dirty", dirty, dirty, "clean Git checkout"),
            ("source archive only", clean, None, "clean Git checkout"),
            ("legacy manifest", None, clean, "does not match"),
            ("Git failed", clean, unreadable, "could not identify the Git checkout"),
        )
        for label, recorded, current, error in cases:
            with self.subTest(label=label):
                record = {"source": recorded, "artifacts": {"B": "same"}, "host": "host", "host_tools": "tools"}
                stderr = StringIO()
                with (
                    patch.object(bootstrap_artifacts, "read_manifest", return_value=record),
                    patch.object(bootstrap_artifacts, "provenance", return_value=current,
                                 side_effect=current if isinstance(current, Exception) else None),
                    patch.object(bootstrap_artifacts, "artifacts", return_value=record["artifacts"]) as read_artifacts,
                    patch.object(bootstrap_artifacts, "fingerprint", return_value=record["host"]),
                    patch.object(bootstrap_artifacts, "tree_fingerprint", return_value=record["host_tools"]),
                    patch.object(bootstrap_artifacts, "verify_checkout"),
                    patch.object(verify, "execute", return_value=0) as execute,
                    redirect_stderr(stderr),
                ):
                    result = verify.main(["generations", "retained"])
                if error is None:
                    self.assertEqual(result, 0)
                    read_artifacts.assert_called_once()
                    execute.assert_called_once()
                else:
                    self.assertEqual(result, 2)
                    self.assertIn(error, stderr.getvalue())
                    read_artifacts.assert_not_called()
                    execute.assert_not_called()


if __name__ == "__main__":
    main()
