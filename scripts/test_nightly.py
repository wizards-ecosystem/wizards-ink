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
            "targets/lexer/afl-output/default/crashes/id-0",
            "targets/lexer/afl-output/default/crashes/README.txt",
            "targets/lexer/afl-output/default/hangs/id-1",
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
            {
                "fuzz/execution.json",
                "fuzz/targets/lexer/afl-output/default/fuzzer_stats",
                "fuzz/targets/lexer/afl-output/default/crashes/id-0",
                "fuzz/targets/lexer/afl-output/default/hangs/id-1",
            },
        )

    def test_a_failing_job_retains_no_report_from_an_earlier_run(self):
        report = self.root / "target" / "miri-scope.lcov"
        report.parent.mkdir(parents=True)
        report.write_text("SF:earlier\n", encoding="utf-8")
        kept = self.root / "target" / "kept"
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
        """Each job runs exactly the commands of the ci.yml job of its name, in order,
        each with the environment its job and its step set.

        Tool installation is the runner's own setup, and a matrix cell's arguments pick
        one cell of what the nightly command runs whole.
        """
        workflow = (ROOT / ".github" / "workflows" / "ci.yml").read_text(encoding="utf-8")
        for job, commands in jobs.items():
            steps = ci_commands(workflow, job)
            self.assertEqual(
                [command for command, _ in steps], [render(argv) for argv in commands], job
            )
            for (_, env), argv in zip(steps, commands):
                self.assertEqual(env, environment(argv), job)

    def assert_scheduled_jobs_run(self, jobs):
        """Every job ci.yml runs only on its schedule or on request is a nightly job."""
        workflow = (ROOT / ".github" / "workflows" / "ci.yml").read_text(encoding="utf-8")
        for job in scheduled_jobs(workflow):
            self.assertIn(job, jobs)

    def test_the_jobs_are_the_scheduled_ci_jobs(self):
        self.assert_jobs_are_ci(nightly.JOBS)

    def test_ci_installs_the_pinned_nightly(self):
        workflow = (ROOT / ".github" / "workflows" / "ci.yml").read_text(encoding="utf-8")
        installed = re.findall(r"toolchain: (nightly\S*)", workflow)
        self.assertEqual(installed, [nightly.NIGHTLY.removeprefix("+")] * 2)

    def test_every_scheduled_ci_job_is_a_nightly_job(self):
        workflow = (ROOT / ".github" / "workflows" / "ci.yml").read_text(encoding="utf-8")
        self.assertEqual(
            scheduled_jobs(workflow), ["compiler-memory", "fuzz", "miri", "asan", "soak"]
        )
        self.assert_scheduled_jobs_run(nightly.JOBS)
        without_asan = {job: commands for job, commands in nightly.JOBS.items() if job != "asan"}
        with self.assertRaises(AssertionError):
            self.assert_scheduled_jobs_run(without_asan)

    def test_the_asan_job_keeps_the_fake_stack_for_the_interpreter_alone(self):
        interp, native = nightly.JOBS["asan"]
        self.assertEqual(
            environment(interp),
            {"RUSTFLAGS": "-Zsanitizer=address", "ASAN_OPTIONS": "detect_leaks=1"},
        )
        self.assertEqual(interp[-1], "interp::")
        self.assertEqual(
            environment(native),
            {
                "RUSTFLAGS": "-Zsanitizer=address",
                "ASAN_OPTIONS": "detect_leaks=1:detect_stack_use_after_return=0",
            },
        )
        self.assertEqual(native[-1], "native::")
        without_leak_check = tuple(word for word in interp if not word.startswith("ASAN_OPTIONS="))
        with self.assertRaises(AssertionError):
            self.assert_jobs_are_ci({"asan": (without_leak_check, native)})
        fake_stack_off = tuple(
            next(word for word in native if word.startswith("ASAN_OPTIONS="))
            if word.startswith("ASAN_OPTIONS=")
            else word
            for word in interp
        )
        with self.assertRaises(AssertionError):
            self.assert_jobs_are_ci({"asan": (fake_stack_off, native)})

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
SCHEDULED = "    if: github.event_name == 'schedule' || inputs.run_soak"


def scheduled_jobs(workflow: str) -> list[str]:
    """The ci.yml jobs that run only on the schedule or on request, in order."""
    lines = workflow.splitlines()
    return [
        lines[at - 1].strip().rstrip(":")
        for at, line in enumerate(lines)
        if line == SCHEDULED and re.fullmatch(r"  [a-z0-9-]+:", lines[at - 1])
    ]


def ci_env(workflow: str, job: str) -> dict[str, str]:
    """The environment a ci.yml job sets for all its steps."""
    lines = workflow.splitlines()
    at = lines.index(f"  {job}:") + 1
    while at < len(lines) and not re.fullmatch(r"  [a-z0-9-]+:", lines[at]):
        if lines[at] == "    env:":
            env = {}
            at += 1
            while at < len(lines) and indentation(lines[at]) == 6:
                name, value = lines[at].strip().split(": ", 1)
                env[name] = value
                at += 1
            return env
        at += 1
    return {}


def environment(argv) -> dict[str, str]:
    """The assignments a command that starts with `env` makes."""
    if not argv or argv[0] != "env":
        return {}
    env = {}
    for word in argv[1:]:
        if not isinstance(word, str) or "=" not in word or word.startswith("-"):
            break
        name, value = word.split("=", 1)
        env[name] = value
    return env


def ci_commands(workflow: str, job: str) -> list[tuple[str, dict[str, str]]]:
    """The cargo and python commands a ci.yml job runs, first occurrence of each, with the
    environment its job and its step set."""
    lines = workflow.splitlines()
    start = lines.index(f"  {job}:") + 1
    stop = next(
        (at for at in range(start, len(lines)) if re.fullmatch(r"  [a-z0-9-]+:", lines[at])),
        len(lines),
    )
    steps: list[tuple[list[str], dict[str, str]]] = []
    at = start
    while at < stop:
        if lines[at].startswith("      - "):
            steps.append(([], {}))
        if steps and lines[at] == "        env:":
            at += 1
            while at < stop and indentation(lines[at]) == 10 and lines[at].strip():
                name, value = lines[at].strip().split(": ", 1)
                steps[-1][1][name] = value
                at += 1
            continue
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
            steps[-1][0].extend(body if value == "|" else [" ".join(line for line in body if line)])
        else:
            steps[-1][0].append(value)
    job_env = ci_env(workflow, job)
    commands: list[tuple[str, dict[str, str]]] = []
    for scripts, step_env in steps:
        for script in scripts:
            for command in re.findall(r"(?:^|\$\()((?:cargo|python) [^)]*)", script):
                command = re.sub(r" --[\w-]+ \$\{\{ matrix\.\w+ \}\}", "", command)
                if not command.startswith(SETUP) and all(seen != command for seen, _ in commands):
                    commands.append((command, {**job_env, **step_env}))
    return commands


def indentation(line: str) -> int:
    return len(line) - len(line.lstrip())


def render(argv) -> str:
    """The command as ci.yml writes it: its environment is the job's, not the line's."""
    words = []
    for word in argv[1 + len(environment(argv)) :] if environment(argv) else argv:
        if isinstance(word, tuple):
            words.append('"${filters[@]}"')
        elif word == nightly.PY:
            words.append("python")
        else:
            words.append(word)
    return " ".join(words)


if __name__ == "__main__":
    unittest.main()
