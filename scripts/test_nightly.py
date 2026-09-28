import hashlib
import json
import subprocess
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

import nightly

ROOT = Path(__file__).resolve().parent.parent


def py(code: str) -> tuple[str, ...]:
    return (nightly.PY, "-c", code)


class NightlyTests(unittest.TestCase):
    def setUp(self):
        self.temp = TemporaryDirectory()
        self.root = Path(self.temp.name) / "repo"
        self.out = Path(self.temp.name) / "evidence"
        self.root.mkdir()
        (self.root / ".gitignore").write_text("/target/\n", encoding="utf-8")
        (self.root / "README.md").write_text("x\n", encoding="utf-8")
        for args in (
            ("init", "-q"),
            ("add", "-A"),
            ("-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "base"),
        ):
            subprocess.run(["git", *args], cwd=self.root, check=True, capture_output=True)
        self.head = subprocess.run(
            ["git", "rev-parse", "HEAD"], cwd=self.root, capture_output=True, text=True
        ).stdout.strip()

    def tearDown(self):
        self.temp.cleanup()

    def run_jobs(self, jobs, **options):
        return nightly.run_nightly(self.root, self.out, jobs=jobs, **options)

    def manifest(self, jobs):
        label = f"{self.head}-{'+'.join(jobs)}"
        return json.loads((self.out / label / "manifest.json").read_text(encoding="utf-8"))

    def test_a_pass_binds_the_revision_and_digests_every_file(self):
        jobs = {"a": (py("print('hello')"),), "b": (py("pass"), py("pass"))}
        self.assertEqual(self.run_jobs(jobs), 0)
        manifest = self.manifest(jobs)
        self.assertEqual(manifest["status"], "pass")
        self.assertEqual(manifest["revision"], self.head)
        run = self.out / f"{self.head}-a+b"
        for name, digest in manifest["files"].items():
            self.assertEqual(hashlib.sha256((run / name).read_bytes()).hexdigest(), digest)
        self.assertIn("hello", (run / "logs" / "a-0.log").read_text())

    def test_a_failing_command_fails_its_job_and_the_next_job_still_runs(self):
        jobs = {"a": (py("raise SystemExit(3)"), py("pass")), "b": (py("pass"),)}
        self.assertEqual(self.run_jobs(jobs), 1)
        manifest = self.manifest(jobs)
        self.assertEqual(manifest["status"], "fail")
        first, second = manifest["jobs"]
        self.assertEqual([command["exit"] for command in first["commands"]], [3])
        self.assertEqual(second["status"], "pass")

    def test_a_command_past_its_deadline_is_killed(self):
        jobs = {"slow": (py("import time; time.sleep(60)"),)}
        self.assertEqual(self.run_jobs(jobs, timeout=1), 1)
        self.assertEqual(self.manifest(jobs)["jobs"][0]["commands"][0]["exit"], "timeout")

    def test_a_passed_revision_is_not_run_again_unless_forced(self):
        jobs = {"a": (py("pass"),)}
        self.run_jobs(jobs)
        calls = []

        def run(argv, root, log, timeout):
            calls.append(argv)
            return 0

        self.assertEqual(self.run_jobs(jobs, run=run), 0)
        self.assertEqual(calls, [])
        self.assertEqual(self.run_jobs(jobs, run=run, force=True), 0)
        self.assertEqual(len(calls), 1)

    def test_a_dirty_tree_is_refused(self):
        (self.root / "README.md").write_text("changed\n", encoding="utf-8")
        with self.assertRaises(nightly.NightlyError):
            self.run_jobs({"a": (py("pass"),)})

    def test_a_job_that_changes_the_source_is_unstable(self):
        jobs = {"a": (py("open('README.md', 'a').write('y')"),)}
        self.assertEqual(self.run_jobs(jobs), 1)
        self.assertEqual(self.manifest(jobs)["status"], "unstable")

    def test_an_interrupt_still_writes_the_manifest(self):
        def run(argv, root, log, timeout):
            raise KeyboardInterrupt

        jobs = {"a": (py("pass"),)}
        self.assertEqual(self.run_jobs(jobs, run=run), 130)
        self.assertEqual(self.manifest(jobs)["status"], "interrupted")

    def test_only_a_jobs_reports_are_retained(self):
        base = self.root / "target" / "fuzz-matrix"
        for name in (
            "execution.json",
            "targets/lexer/afl-output/default/fuzzer_stats",
            "targets/lexer/afl-output/default/queue/id-0",
            "build/debug/lexer",
        ):
            (base / name).parent.mkdir(parents=True, exist_ok=True)
            (base / name).write_text("r\n", encoding="utf-8")
        jobs = {"fuzz": (py("pass"),)}
        self.run_jobs(jobs)
        retained = {name for name in self.manifest(jobs)["files"] if name.startswith("fuzz/")}
        self.assertEqual(
            retained,
            {"fuzz/execution.json", "fuzz/targets/lexer/afl-output/default/fuzzer_stats"},
        )

    def test_the_jobs_are_the_scheduled_ci_jobs(self):
        ci = (ROOT / ".github" / "workflows" / "ci.yml").read_text(encoding="utf-8")
        ci = " ".join(ci.split())
        for commands in nightly.JOBS.values():
            for argv in commands:
                words = [word for word in argv if word not in (nightly.PY, "+nightly")]
                self.assertIn(" ".join(words[:4]), ci)
                for word in words:
                    if word.startswith("every_") or word.startswith("scripts/"):
                        self.assertIn(word, ci)


if __name__ == "__main__":
    unittest.main()
