import hashlib
import json
import re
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

        def run(argv, root, log, timeout, errors):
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
        def run(argv, root, log, timeout, errors):
            raise KeyboardInterrupt

        jobs = {"a": (py("pass"),)}
        self.assertEqual(self.run_jobs(jobs, run=run), 130)
        self.assertEqual(self.manifest(jobs)["status"], "interrupted")

    def test_only_a_jobs_reports_are_retained(self):
        names = (
            "execution.json",
            "targets/lexer/afl-output/default/fuzzer_stats",
            "targets/lexer/afl-output/default/queue/id-0",
            "build/debug/lexer",
        )
        write = (
            "import pathlib\n"
            f"for name in {names!r}:\n"
            "    path = pathlib.Path('target/fuzz-matrix') / name\n"
            "    path.parent.mkdir(parents=True, exist_ok=True)\n"
            "    path.write_text('r')\n"
        )
        jobs = {"fuzz": (py(write),)}
        self.run_jobs(jobs)
        retained = {name for name in self.manifest(jobs)["files"] if name.startswith("fuzz/")}
        self.assertEqual(
            retained,
            {"fuzz/execution.json", "fuzz/targets/lexer/afl-output/default/fuzzer_stats"},
        )

    def test_a_failing_job_retains_no_report_from_an_earlier_run(self):
        report = self.root / "target" / "miri-scope.lcov"
        report.parent.mkdir(parents=True)
        report.write_text("SF:earlier\n", encoding="utf-8")
        kept = self.root / "target" / "debug" / "kept"
        kept.parent.mkdir()
        kept.write_text("build\n", encoding="utf-8")
        jobs = {"miri": (py("raise SystemExit(1)"),)}
        self.assertEqual(self.run_jobs(jobs), 1)
        manifest = self.manifest(jobs)
        self.assertEqual(manifest["jobs"][0]["status"], "fail")
        self.assertFalse(report.exists())
        self.assertFalse(any(name.startswith("miri/") for name in manifest["files"]))
        self.assertTrue(kept.exists())

    def test_a_passing_job_retains_the_report_it_wrote(self):
        report = self.root / "target" / "miri-scope.lcov"
        report.parent.mkdir(parents=True)
        report.write_text("SF:earlier\n", encoding="utf-8")
        write = "import pathlib; pathlib.Path('target/miri-scope.lcov').write_text('SF:now')"
        jobs = {"miri": (py(write),)}
        self.assertEqual(self.run_jobs(jobs), 0)
        run = self.out / f"{self.head}-miri"
        self.assertEqual((run / "miri" / "miri-scope.lcov").read_text(), "SF:now")

    def test_a_command_reads_the_stdout_an_earlier_command_printed(self):
        lines = py("import sys; print('--a'); print('noise', file=sys.stderr); print('b c')")
        check = py("import sys; raise SystemExit(sys.argv[1:] != ['--a', 'b c', 'end'])")
        jobs = {"j": (lines, (*check, lines, "end"))}
        self.assertEqual(self.run_jobs(jobs), 0)
        first, second = self.manifest(jobs)["jobs"][0]["commands"]
        self.assertEqual(second["argv"], [*check, "--a", "b c", "end"])
        self.assertEqual(second["exit"], 0)
        run = self.out / f"{self.head}-j"
        self.assertIn("noise", (run / first["stderr"]).read_text())
        self.assertNotIn("stderr", second)

    def test_a_failing_input_command_fails_its_job_before_the_reader_runs(self):
        failing = py("print('x'); raise SystemExit(2)")
        jobs = {"j": (failing, (*py("pass"), failing)), "k": (py("pass"),)}
        self.assertEqual(self.run_jobs(jobs), 1)
        first, second = self.manifest(jobs)["jobs"]
        self.assertEqual(first["status"], "fail")
        self.assertEqual([command["exit"] for command in first["commands"]], [2])
        self.assertEqual(second["status"], "pass")

    def test_an_input_command_past_its_deadline_fails_its_job(self):
        slow = py("import time; time.sleep(60)")
        jobs = {"j": (slow, (*py("pass"), slow))}
        self.assertEqual(self.run_jobs(jobs, timeout=1), 1)
        commands = self.manifest(jobs)["jobs"][0]["commands"]
        self.assertEqual([command["exit"] for command in commands], ["timeout"])

    def test_reading_a_command_that_does_not_run_earlier_is_refused(self):
        later = py("print('x')")
        with self.assertRaises(nightly.NightlyError):
            self.run_jobs({"j": ((*py("pass"), later), later)})
        self.assertFalse(self.out.exists())

    def assert_jobs_are_ci(self, jobs):
        """Each job runs exactly the commands of the ci.yml job of its name, in order.

        Tool installation is the runner's own setup, and a matrix cell's arguments pick
        one cell of what the nightly command runs whole.
        """
        workflow = (ROOT / ".github" / "workflows" / "ci.yml").read_text(encoding="utf-8")
        for job, commands in jobs.items():
            self.assertEqual(ci_commands(workflow, job), [render(argv) for argv in commands], job)

    def test_the_jobs_are_the_scheduled_ci_jobs(self):
        self.assert_jobs_are_ci(nightly.JOBS)

    def test_the_ci_check_fails_when_a_job_drifts(self):
        miri = nightly.JOBS["miri"]
        without_scope_check = tuple(
            argv for argv in miri if "--check" not in argv or "scripts/miri_scope.py" not in argv
        )
        self.assertEqual(len(without_scope_check), len(miri) - 1)
        with self.assertRaises(AssertionError):
            self.assert_jobs_are_ci({"miri": without_scope_check})
        unthreaded = tuple(
            tuple(word for word in argv if word != "--test-threads=1") for argv in miri
        )
        with self.assertRaises(AssertionError):
            self.assert_jobs_are_ci({"miri": unthreaded})

    def test_the_miri_scope_report_is_retained(self):
        coverage = next(argv for argv in nightly.JOBS["miri"] if "llvm-cov" in argv)
        report = coverage[coverage.index("--output-path") + 1]
        source, patterns = nightly.RETAIN["miri"]
        self.assertIn(Path(report).relative_to(source).as_posix(), patterns)


SETUP = ("cargo install ", "cargo fetch ")


def ci_commands(workflow: str, job: str) -> list[str]:
    """The cargo and python commands a ci.yml job runs, first occurrence of each."""
    lines = workflow.splitlines()
    start = lines.index(f"  {job}:") + 1
    stop = next(
        (at for at in range(start, len(lines)) if re.fullmatch(r"  [a-z0-9-]+:", lines[at])),
        len(lines),
    )
    scripts = []
    at = start
    while at < stop:
        match = re.fullmatch(r"(\s*)(?:- )?run: ?(.*)", lines[at])
        at += 1
        if not match:
            continue
        indent, value = len(match.group(1)), match.group(2)
        if value in ("|", ">-"):
            body = []
            while at < stop and (not lines[at].strip() or indentation(lines[at]) > indent):
                body.append(lines[at].strip())
                at += 1
            scripts += body if value == "|" else [" ".join(body)]
        else:
            scripts.append(value)
    commands = []
    for script in scripts:
        for command in re.findall(r"(?:^|\$\()((?:cargo|python) [^)]*)", script):
            command = re.sub(r" --[\w-]+ \$\{\{ matrix\.\w+ \}\}", "", command)
            if not command.startswith(SETUP) and command not in commands:
                commands.append(command)
    return commands


def indentation(line: str) -> int:
    return len(line) - len(line.lstrip())


def render(argv) -> str:
    words = []
    for word in argv:
        if isinstance(word, tuple):
            words.append('"${filters[@]}"')
        elif word == nightly.PY:
            words.append("python")
        elif word != "+nightly":
            words.append(word)
    return " ".join(words)


if __name__ == "__main__":
    unittest.main()
