import os
import subprocess
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

import restore_evidence

SCOPE_REVIEW = "evals/leetcode/results/scope-review-2026-09-05.json"
CASES = "evals/leetcode/comparisons/arrays/cases.json"
IGNORED = "/evals/leetcode/results/\n/evals/leetcode/comparisons/*/*.json\n"


def git(root, *args):
    return subprocess.run(["git", *args], cwd=root, check=True, capture_output=True, text=True).stdout.strip()


class RestoreTests(unittest.TestCase):
    def setUp(self):
        self.temp = TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.base = Path(self.temp.name)
        home = self.base / "home"
        (home / "xdg").mkdir(parents=True)
        (home / "gitconfig").write_text(
            "[user]\n\tname = t\n\temail = t@example.invalid\n[commit]\n\tgpgsign = false\n[tag]\n\tgpgSign = false\n"
            "[core]\n\tautocrlf = false\n\tfsmonitor = false\n[init]\n\tdefaultBranch = main\n[gc]\n\tauto = 0\n",
            encoding="utf-8",
        )
        environment = {key: value for key, value in os.environ.items() if not key.startswith("GIT_")}
        environment.update(
            {
                "HOME": str(home),
                "XDG_CONFIG_HOME": str(home / "xdg"),
                "GIT_CONFIG_NOSYSTEM": "1",
                "GIT_CONFIG_GLOBAL": str(home / "gitconfig"),
                "GIT_TERMINAL_PROMPT": "0",
            }
        )
        isolated = patch.dict(os.environ, environment, clear=True)
        isolated.start()
        self.addCleanup(isolated.stop)
        sleeping = patch.object(restore_evidence.time, "sleep")
        self.sleep = sleeping.start()
        self.addCleanup(sleeping.stop)

    def clone_with(self, *paths):
        origin = self.base / "origin"
        origin.mkdir()
        git(origin, "init", "-q")
        for path in paths:
            data = origin / path
            data.parent.mkdir(parents=True, exist_ok=True)
            data.write_bytes(b"{}\r\n")
        (origin / ".gitignore").write_text(IGNORED, encoding="utf-8")
        git(origin, "add", "-f", "-A")
        git(origin, "commit", "-qm", "evidence")
        git(origin, "tag", "-a", restore_evidence.TAG, "-m", "evidence")
        git(origin, "rm", "-rq", "--cached", "evals")
        git(origin, "commit", "-qm", "removed")
        clone = self.base / "clone"
        git(self.base, "clone", "-q", "--no-tags", origin.as_uri(), str(clone))
        return clone

    def test_a_fetched_tag_restores_the_exact_bytes_and_leaves_a_clean_tree(self):
        clone = self.clone_with(SCOPE_REVIEW, CASES)
        self.assertEqual(restore_evidence.restore(clone), 0)
        self.assertEqual((clone / SCOPE_REVIEW).read_bytes(), b"{}\r\n")
        self.assertEqual((clone / CASES).read_bytes(), b"{}\r\n")
        self.assertEqual(git(clone, "status", "--porcelain"), "")

    def test_a_tag_that_cannot_be_fetched_fails_after_its_retries(self):
        clone = self.clone_with(SCOPE_REVIEW, CASES)
        git(clone, "remote", "set-url", "origin", str(self.base / "missing"))
        self.assertEqual(restore_evidence.restore(clone), 1)
        self.assertEqual(self.sleep.call_count, restore_evidence.ATTEMPTS - 1)
        self.assertFalse((clone / "evals/leetcode/results").exists())

    def test_a_tag_missing_the_data_the_tests_read_fails(self):
        clone = self.clone_with("evals/leetcode/results/other.json", CASES)
        self.assertEqual(restore_evidence.restore(clone), 1)


if __name__ == "__main__":
    unittest.main()
