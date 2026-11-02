import subprocess
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

import restore_evidence


def git(root, *args):
    return subprocess.run(["git", *args], cwd=root, check=True, capture_output=True, text=True).stdout.strip()


class RestoreTests(unittest.TestCase):
    def setUp(self):
        self.temp = TemporaryDirectory()
        base = Path(self.temp.name)
        self.origin = base / "origin"
        self.origin.mkdir()
        git(self.origin, "init", "-q")
        data = self.origin / "evals/leetcode/results/run.json"
        data.parent.mkdir(parents=True)
        data.write_bytes(b"{}\r\n")
        cases = self.origin / "evals/leetcode/comparisons/arrays/cases.json"
        cases.parent.mkdir(parents=True)
        cases.write_bytes(b"[]\n")
        ignored = "/evals/leetcode/results/\n/evals/leetcode/comparisons/*/*.json\n"
        (self.origin / ".gitignore").write_text(ignored, encoding="utf-8")
        git(self.origin, "add", "-f", "-A")
        git(self.origin, "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "evidence")
        git(self.origin, "-c", "user.name=t", "-c", "user.email=t@t", "tag", "-a", restore_evidence.TAG, "-m", "evidence")
        git(self.origin, "rm", "-rq", "--cached", "evals")
        git(self.origin, "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "removed")
        self.clone = base / "clone"
        git(base, "clone", "-q", "--no-tags", self.origin.as_uri(), str(self.clone))
        sleeping = patch.object(restore_evidence.time, "sleep")
        self.sleep = sleeping.start()
        self.addCleanup(sleeping.stop)

    def tearDown(self):
        self.temp.cleanup()

    def test_a_fetched_tag_restores_the_exact_bytes_and_leaves_a_clean_tree(self):
        self.assertEqual(restore_evidence.restore(self.clone), 0)
        restored = self.clone / "evals/leetcode/results/run.json"
        self.assertEqual(restored.read_bytes(), b"{}\r\n")
        self.assertEqual((self.clone / "evals/leetcode/comparisons/arrays/cases.json").read_bytes(), b"[]\n")
        self.assertEqual(git(self.clone, "status", "--porcelain"), "")

    def test_a_tag_that_cannot_be_fetched_fails_after_its_retries(self):
        git(self.clone, "remote", "set-url", "origin", str(self.clone.parent / "missing"))
        self.assertEqual(restore_evidence.restore(self.clone), 1)
        self.assertEqual(self.sleep.call_count, restore_evidence.ATTEMPTS - 1)
        self.assertFalse((self.clone / "evals/leetcode/results").exists())


if __name__ == "__main__":
    unittest.main()
