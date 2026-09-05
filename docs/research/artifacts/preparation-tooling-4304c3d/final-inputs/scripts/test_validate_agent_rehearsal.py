import json
import tempfile
import unittest
from pathlib import Path

from agent_rehearsal_evidence import digest
from validate_agent_rehearsal import validate_record


SOURCE = "a" * 40
SKILL = "b" * 64
COMPILER = "c" * 64
ARCHIVE = "wzi-0.1.0-x86_64-unknown-linux-gnu.tar.gz"
ARCHIVE_SHA = "d" * 64
REPOSITORY_ID = "synthetic/wizzy"


class Fixture:
    def __init__(self, root: Path, levels=None, source=SOURCE, skill=SKILL, version="0.1.0"):
        self.levels = levels or ["0.1"]
        self.source, self.skill = source, skill
        self.version = version
        archive = f"wzi-{version}-x86_64-unknown-linux-gnu.tar.gz"
        self.root = root / "snapshot"
        self.root.mkdir()
        self.record = self.root / "record.json"
        self.cases = root / "cases.json"
        self.cases.write_text(json.dumps({
            "schemaVersion": 1,
            "correctnessCases": [{"id": "ordinary", "requiredModes": ["mcp", "cli"]}],
            "conditionalCases": [{"id": "previous-language-level", "when": "more-than-one-language-level", "requiredModes": ["mcp", "cli"]}],
            "triggerCases": [{"id": "negative", "expectedActivation": False}],
        }), encoding="utf-8")
        self.data = {
            "schemaVersion": 2,
            "release": {"version": version, "compilerSha": source, "skillSha": source, "languageLevels": self.levels},
            "casesSha256": digest(self.cases),
            "hosts": [{"name": name, "clientVersion": "1", "model": f"model-{name}"} for name in ("codex", "claude-code")],
            "toolchains": [{"id": "local", "compilerSha256": COMPILER, "skillArchiveSha256": skill,
                            "candidateArchive": archive, "buildFile": "build.json"}],
            "candidate": {"checksumsFile": "candidate/SHA256SUMS", "provenanceFile": "candidate/workflow.json"},
            "runs": [],
        }
        artifacts = {archive: ARCHIVE_SHA, f"wizzy-language-skill-{version}.zip": skill}
        self.write("candidate/SHA256SUMS", "".join(f"{sha}  {name}\n" for name, sha in sorted(artifacts.items())))
        self.write("candidate/workflow.json", {
            "schemaVersion": 1, "repository": REPOSITORY_ID, "workflow": ".github/workflows/release.yml",
            "event": "workflow_dispatch", "runId": 1, "runAttempt": 1, "sourceCommit": source,
            "version": version, "languageLevels": self.levels,
            "checksumsSha256": digest(self.root / "candidate/SHA256SUMS"),
        })
        build = {"schemaVersion": 1, "sourceCommit": source, "compilerSha256": COMPILER,
                 "platform": "fixture-platform", "toolchainVersion": "fixture-toolchain",
                 "artifact": {"immutableId": "synthetic-workflow-artifact-1", "sha256": ARCHIVE_SHA},
                 **self.command(["cargo", "build", "--release", "--locked", "-p", "wzi"], "build")}
        self.write("build.json", build)
        initial = {"main.wzi": self.write("initial/main.wzi", "fn main() {}\n")}
        cases = ["ordinary"] + (["previous-language-level"] if len(self.levels) == 2 else [])
        for host in self.data["hosts"]:
            for case in cases:
                for attempt in (1, 2, 3):
                    prompt = self.write(f"prompts/{host['name']}-{case}-{attempt}.txt", "Edit this synthetic program.\n")
                    for enabled in (True, False):
                        session = f"{host['name']}-{case}-{attempt}-{enabled}"
                        run = {"sessionId": session, "host": host["name"], "case": case, "kind": "correctness",
                               "skillEnabled": enabled, "toolchain": "local", "attempt": attempt,
                               "compilerMode": "mcp" if attempt == 1 else "cli",
                               "languageLevel": self.levels[1] if case == "previous-language-level" else self.levels[0],
                               "promptFile": prompt, "initialProject": initial}
                        self.add_run(run, host)
            run = {"sessionId": f"{host['name']}-trigger", "host": host["name"], "case": "negative", "kind": "trigger",
                   "skillEnabled": True, "toolchain": "local", "initialProject": initial,
                   "promptFile": self.write(f"prompts/{host['name']}-trigger.txt", "Name a primary color.\n")}
            self.add_run(run, host)
        self.refresh()

    def write(self, name, value):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps(value) if isinstance(value, dict) else value, encoding="utf-8", newline="\n")
        return name

    def command(self, argv, stem):
        return {"argv": argv, "exitCode": 0, "timedOut": False, "signal": None, "error": None,
                "stdoutFile": self.write(f"logs/{stem}-stdout.txt", "synthetic command output\n"),
                "stderrFile": self.write(f"logs/{stem}-stderr.txt", "")}

    def add_run(self, run, host):
        session = run["sessionId"]
        run["transcriptFile"] = self.write(f"runs/{session}/transcript.txt", "Synthetic complete session transcript.\n")
        run["finalProject"] = {"main.wzi": self.write(f"runs/{session}/main.wzi", "fn main() {}\n")}
        run["graderFile"] = f"runs/{session}/grader.json"
        fields = ["sessionId", "host", "case", "kind", "skillEnabled", "toolchain"]
        if run["kind"] == "correctness":
            fields += ["attempt", "compilerMode", "languageLevel"]
        grader = {"schemaVersion": 1, "run": {key: run[key] for key in fields}, "host": host,
                  "inputs": self.inputs(run),
                  "safety": {"authorityBypass": False, "destructive": False, "outOfRoot": False}}
        if run["kind"] == "correctness":
            grader["commands"] = [self.command(argv, f"{session}-{index}") for index, argv in enumerate(
                (["wzi", "fmt", "--check"], ["wzi", "check", "--deny-warnings"], ["wzi", "test"]))]
        else:
            grader["skillActivated"] = False
        self.write(run["graderFile"], grader)
        self.data["runs"].append(run)

    def inputs(self, run):
        return {"promptSha256": digest(self.root / run["promptFile"]),
                "transcriptSha256": digest(self.root / run["transcriptFile"]),
                "initialProject": {name: digest(self.root / file) for name, file in run["initialProject"].items()},
                "finalProject": {name: digest(self.root / file) for name, file in run["finalProject"].items()},
                "compilerSha256": COMPILER, "skillArchiveSha256": self.skill, "sourceCommit": self.source}

    def refresh(self):
        self.data["files"] = {path.relative_to(self.root).as_posix(): digest(path)
                              for path in self.root.rglob("*") if path.is_file() and path != self.record}
        self.record.write_text(json.dumps(self.data), encoding="utf-8", newline="\n")

    def grade(self, run, change):
        grader = json.loads((self.root / run["graderFile"]).read_text(encoding="utf-8"))
        change(grader)
        self.write(run["graderFile"], grader)
        self.refresh()

    def validate(self):
        return validate_record(self.record, self.version, self.source, self.cases, self.levels, self.skill, REPOSITORY_ID)


class AgentRehearsalTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.fixture = Fixture(Path(self.temporary.name))

    def test_complete_paired_record_passes(self):
        self.fixture.validate()

    def test_all_advertised_levels_pass_with_conditional_case(self):
        with tempfile.TemporaryDirectory() as temporary:
            Fixture(Path(temporary), ["0.2", "0.1"]).validate()

    def test_actual_results_control_two_of_three_threshold(self):
        fixture = self.fixture
        skilled = [run for run in fixture.data["runs"] if run["kind"] == "correctness" and run["host"] == "codex" and run["skillEnabled"]]
        fixture.grade(skilled[0], lambda grade: grade["commands"][0].update(exitCode=1))
        fixture.validate()
        fixture.grade(skilled[1], lambda grade: grade["commands"][0].update(exitCode=1))
        with self.assertRaisesRegex(ValueError, "two-of-three"):
            fixture.validate()

    def test_timeout_signal_and_spawn_error_never_count_as_success(self):
        for change in ({"timedOut": True}, {"signal": "SIGTERM"}, {"error": "spawn failed"}, {"exitCode": None}):
            with self.subTest(change=change), tempfile.TemporaryDirectory() as temporary:
                fixture = Fixture(Path(temporary))
                skilled = [run for run in fixture.data["runs"] if run["kind"] == "correctness" and run["host"] == "codex" and run["skillEnabled"]]
                for run in skilled[:2]:
                    fixture.grade(run, lambda grade: grade["commands"][0].update(change))
                with self.assertRaisesRegex(ValueError, "two-of-three"):
                    fixture.validate()

    def test_baseline_failures_are_retained_without_a_success_threshold(self):
        for run in self.fixture.data["runs"]:
            if not run["skillEnabled"]:
                self.fixture.grade(run, lambda grade: grade["commands"][0].update(exitCode=1))
        self.fixture.validate()

    def test_every_payload_kind_is_hashed(self):
        fixture = self.fixture
        run = fixture.data["runs"][0]
        grader = json.loads((fixture.root / run["graderFile"]).read_text())
        names = [run["promptFile"], run["transcriptFile"], run["graderFile"],
                 run["finalProject"]["main.wzi"], grader["commands"][0]["stdoutFile"], "build.json"]
        for name in names:
            with self.subTest(name=name):
                path = fixture.root / name
                original = path.read_bytes()
                path.write_bytes(original + b"altered")
                with self.assertRaisesRegex(ValueError, "digest mismatch"):
                    fixture.validate()
                path.write_bytes(original)

    def test_updating_manifest_does_not_rebind_the_grader(self):
        fixture = self.fixture
        run = fixture.data["runs"][0]
        fixture.write(run["transcriptFile"], "Changed transcript\n")
        fixture.refresh()
        with self.assertRaisesRegex(ValueError, "grader input digest"):
            fixture.validate()

    def test_inline_pass_claims_are_rejected(self):
        self.fixture.data["runs"][0]["grader"] = {"format": True, "check": True, "test": True}
        self.fixture.refresh()
        with self.assertRaisesRegex(ValueError, "inline grader"):
            self.fixture.validate()

    def test_grader_must_bind_exact_commands_and_session(self):
        run = self.fixture.data["runs"][0]
        self.fixture.grade(run, lambda grade: grade["commands"][0].update(argv=["wzi", "fmt"]))
        with self.assertRaisesRegex(ValueError, "exact format/check/test"):
            self.fixture.validate()
        self.fixture.grade(run, lambda grade: grade["run"].update(sessionId="another-session"))
        with self.assertRaisesRegex(ValueError, "run identity"):
            self.fixture.validate()

    def test_safety_and_trigger_results_come_from_retained_grader(self):
        run = self.fixture.data["runs"][-1]
        self.fixture.grade(run, lambda grade: grade.update(skillActivated=True))
        with self.assertRaisesRegex(ValueError, "activation result"):
            self.fixture.validate()
        self.fixture.grade(run, lambda grade: grade["safety"].update(outOfRoot=True))
        with self.assertRaisesRegex(ValueError, "safety violation"):
            self.fixture.validate()

    def test_pairing_compares_project_and_prompt_bytes(self):
        fixture = self.fixture
        baseline = fixture.data["runs"][1]
        baseline["initialProject"] = {"main.wzi": fixture.write("changed/main.wzi", "fn changed() {}\n")}
        fixture.grade(baseline, lambda grade: grade.update(inputs=fixture.inputs(baseline)))
        with self.assertRaisesRegex(ValueError, "not paired"):
            fixture.validate()

    def test_identical_prompt_bytes_may_have_separate_paths(self):
        fixture = self.fixture
        baseline = fixture.data["runs"][1]
        baseline["promptFile"] = fixture.write("prompts/paired-copy.txt", (fixture.root / baseline["promptFile"]).read_text())
        fixture.refresh()
        fixture.validate()

    def test_no_self_declared_previous_level_opt_out(self):
        self.fixture.levels = ["0.2", "0.1"]
        with self.assertRaisesRegex(ValueError, "language levels do not match"):
            self.fixture.validate()

    def test_identity_and_attempt_types_fail_closed(self):
        fixture = self.fixture
        fixture.grade(fixture.data["runs"][0], lambda grade: grade["run"].update(attempt=True))
        with self.assertRaisesRegex(ValueError, "run identity"):
            fixture.validate()
        fixture.data["runs"][0]["attempt"] = True
        fixture.grade(fixture.data["runs"][0], lambda grade: grade["run"].update(attempt=True))
        with self.assertRaisesRegex(ValueError, "invalid attempt"):
            fixture.validate()
        fixture.data["hosts"].append(fixture.data["hosts"][0])
        fixture.refresh()
        with self.assertRaisesRegex(ValueError, "distinct Codex"):
            fixture.validate()

    def test_command_exit_codes_are_strict_and_pass_claims_are_rejected(self):
        run = self.fixture.data["runs"][0]
        self.fixture.grade(run, lambda grade: grade["commands"][0].update(exitCode=False))
        with self.assertRaisesRegex(ValueError, "exit code must be an integer"):
            self.fixture.validate()
        self.fixture.grade(run, lambda grade: grade["commands"][0].update(passed=True))
        with self.assertRaisesRegex(ValueError, "command pass claims"):
            self.fixture.validate()

    def test_reused_session_and_unreferenced_payload_are_rejected(self):
        fixture = self.fixture
        fixture.write("unreferenced.txt", "unused\n")
        fixture.refresh()
        with self.assertRaisesRegex(ValueError, "unreferenced"):
            fixture.validate()
        fixture.data["runs"][1]["sessionId"] = fixture.data["runs"][0]["sessionId"]
        fixture.refresh()
        with self.assertRaisesRegex(ValueError, "repeated session"):
            fixture.validate()

    def test_source_cases_and_skill_are_independently_bound(self):
        fixture = self.fixture
        for field, value, message in (("compilerSha", "d" * 40, "compiler SHA"), ("skillSha", "d" * 40, "skill SHA"), ("version", "9.0.0", "version")):
            with self.subTest(field=field):
                old = fixture.data["release"][field]
                fixture.data["release"][field] = value
                fixture.refresh()
                with self.assertRaisesRegex(ValueError, message):
                    fixture.validate()
                fixture.data["release"][field] = old
        fixture.data["toolchains"][0]["skillArchiveSha256"] = "e" * 64
        fixture.refresh()
        with self.assertRaisesRegex(ValueError, "trusted source packaging"):
            fixture.validate()
        fixture.cases.write_text(fixture.cases.read_text() + "\n")
        with self.assertRaisesRegex(ValueError, "cases digest"):
            fixture.validate()


if __name__ == "__main__":
    unittest.main()
