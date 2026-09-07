import contextlib
import hashlib
import io
import json
import os
import stat
import subprocess
import sys
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest import mock

import check_change_contract as checker

SCRIPT = Path(__file__).with_name("check_change_contract.py")
ZERO = "0" * 40
MISSING = "f" * 40


def setUpModule():
    try:
        subprocess.run(["git", "--version"], capture_output=True, check=True)
    except (OSError, subprocess.CalledProcessError) as error:
        raise RuntimeError(f"git is required to run these tests: {error}")


def sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def git_environment(home: Path) -> dict[str, str]:
    hooks = home / "hooks"
    hooks.mkdir(parents=True)
    (home / "xdg").mkdir()
    (home / "gitconfig").write_text(
        "[user]\n\tname = Contract Tests\n\temail = contract-tests@example.invalid\n"
        "[commit]\n\tgpgsign = false\n[tag]\n\tgpgSign = false\n"
        f"[core]\n\thooksPath = {hooks.as_posix()}\n\tautocrlf = false\n\tfsmonitor = false\n"
        "[init]\n\tdefaultBranch = main\n[gc]\n\tauto = 0\n",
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
            "GIT_AUTHOR_DATE": "2026-01-01T00:00:00+0000",
            "GIT_COMMITTER_DATE": "2026-01-01T00:00:00+0000",
            "PYTHONIOENCODING": "utf-8",
        }
    )
    return environment


class Repository:
    def __init__(self, root: Path, environment: dict[str, str]):
        self.root = root
        self.environment = environment
        root.mkdir(parents=True)
        self.git("init", "--quiet")

    def git(self, *arguments: str, check: bool = True) -> subprocess.CompletedProcess:
        result = subprocess.run(
            ["git", "-C", str(self.root), *arguments],
            capture_output=True,
            env=self.environment,
        )
        if check and result.returncode != 0:
            raise AssertionError(f"git {arguments} failed: {result.stderr.decode('utf-8', 'replace')}")
        return result

    def write(self, relative: str, text: str) -> None:
        path = self.root / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8", newline="\n")

    def commit(self, message: str) -> str:
        self.git("add", "-A", "--", ".")
        self.git("commit", "--quiet", "--allow-empty", "-m", message)
        return self.head()

    def head(self) -> str:
        return self.git("rev-parse", "--verify", "HEAD").stdout.decode("ascii").strip()

    def tree(self, commit: str) -> str:
        return self.git("rev-parse", "--verify", f"{commit}^{{tree}}").stdout.decode("ascii").strip()

    def tracks_file_modes(self) -> bool:
        return self.git("config", "--get", "core.filemode").stdout.decode("ascii").strip() == "true"

    def make_executable(self, relative: str) -> None:
        """Turns on the executable bit in both places Git compares, so the
        committed change is mode-only and the checkout stays clean where the
        filesystem tracks modes and where it does not."""
        path = self.root / relative
        path.chmod(path.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
        self.git("update-index", "--chmod=+x", relative)

    def porcelain(self) -> bytes:
        return self.git("status", "--porcelain").stdout


def write_contract(directory: Path, base: str, allowed, text=None, **fields) -> tuple[Path, str]:
    path = directory / "contract.json"
    if text is None:
        document = {
            "schemaVersion": 1,
            "baseCommit": base,
            "objective": "Exercise the checker.",
            "allowedPaths": list(allowed),
            "acceptance": ["The change stays inside its declared paths."],
        }
        document.update(fields)
        text = json.dumps(document, indent=2) + "\n"
    data = text.encode("utf-8") if isinstance(text, str) else text
    path.write_bytes(data)
    return path, sha256(data)


def run_checker(repository, contract, digest, head, environment, *, as_json=True, script=SCRIPT):
    command = [
        sys.executable,
        str(script),
        "--repo",
        str(repository),
        "--contract",
        str(contract),
        "--expected-contract-sha256",
        digest,
        "--head",
        head,
    ]
    if as_json:
        command.append("--json")
    return subprocess.run(command, capture_output=True, env=environment)


def report_of(result: subprocess.CompletedProcess) -> dict:
    return json.loads(result.stdout.decode("utf-8"))


class CheckerCase(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory(prefix="change-contract-")
        self.addCleanup(directory.cleanup)
        self.home = Path(directory.name)
        self.environment = git_environment(self.home / "home")
        self.repo = Repository(self.home / "repo", self.environment)
        self.repo.write("src/a.rs", "fn a() {}\n")
        self.repo.write("src/b.rs", "fn b() {}\n")
        self.repo.write("Cargo.toml", '[package]\nname = "fixture"\n')
        self.repo.write("README.md", "# fixture\n")
        self.base = self.repo.commit("base")

    def check(self, allowed, head=None, base=None, as_json=True, **fields):
        contract, digest = write_contract(self.home, base or self.base, allowed, **fields)
        return run_checker(
            self.repo.root, contract, digest, head or self.repo.head(), self.environment, as_json=as_json
        )

    def assertWithin(self, result, changed):
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        report = report_of(result)
        self.assertEqual(report["scopeStatus"], "within-declared-paths")
        self.assertEqual(report["acceptanceStatus"], "not-evaluated")
        self.assertEqual(report["outOfScope"], [])
        self.assertEqual([change["path"] for change in report["changes"]], list(changed))
        return report

    def assertOutOfScope(self, result, out_of_scope):
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        report = report_of(result)
        self.assertEqual(report["scopeStatus"], "out-of-scope")
        self.assertEqual(report["acceptanceStatus"], "not-evaluated")
        self.assertEqual(report["outOfScope"], list(out_of_scope))
        return report

    def assertError(self, result, code):
        self.assertEqual(result.returncode, 2, result.stdout + result.stderr)
        error = report_of(result)["error"]
        self.assertEqual(error["code"], code, error)
        self.assertNotIn("scopeStatus", report_of(result))
        return error

    def run_main(self, contract, digest, head, environment=None):
        argv = [
            "--repo", str(self.repo.root), "--contract", str(contract),
            "--expected-contract-sha256", digest, "--head", head, "--json",
        ]
        out = io.StringIO()
        with mock.patch.dict(os.environ, environment or self.environment, clear=True):
            with contextlib.redirect_stdout(out), contextlib.redirect_stderr(io.StringIO()):
                code = checker.main(argv)
        return code, json.loads(out.getvalue())


class ValidComparisonTests(CheckerCase):
    def test_base_equal_to_head_reports_no_changes(self):
        report = self.assertWithin(self.check(["src/a.rs"], head=self.base), [])
        self.assertEqual(report["baseCommit"], self.base)
        self.assertEqual(report["headCommit"], self.base)
        self.assertEqual(report["baseTree"], report["headTree"])

    def test_an_allowed_modification_addition_and_deletion_pass(self):
        self.repo.write("src/a.rs", "fn a() -> u8 { 1 }\n")
        self.repo.write("src/c.rs", "fn c() {}\n")
        (self.repo.root / "src/b.rs").unlink()
        head = self.repo.commit("allowed edits")
        allowed = ["src/a.rs", "src/b.rs", "src/c.rs"]
        report = self.assertWithin(self.check(allowed), allowed)
        statuses = {change["path"]: change["status"] for change in report["changes"]}
        self.assertEqual(statuses, {"src/a.rs": "M", "src/b.rs": "D", "src/c.rs": "A"})
        deleted = next(change for change in report["changes"] if change["path"] == "src/b.rs")
        self.assertEqual((deleted["newMode"], deleted["newObject"]), ("000000", ZERO))
        self.assertEqual(report["headCommit"], head)
        self.assertEqual(report["headTree"], self.repo.tree(head))
        self.assertEqual(report["baseTree"], self.repo.tree(self.base))

    def test_a_change_several_commits_before_head_is_still_reported(self):
        self.repo.write("src/a.rs", "fn a() -> u8 { 1 }\n")
        self.repo.commit("early change")
        self.repo.commit("empty one")
        self.repo.commit("empty two")
        self.assertOutOfScope(self.check(["README.md"]), ["src/a.rs"])
        self.assertWithin(self.check(["src/a.rs"]), ["src/a.rs"])

    def test_json_output_is_byte_stable_and_carries_exactly_the_documented_keys(self):
        self.repo.write("src/a.rs", "fn a() -> u8 { 1 }\n")
        self.repo.commit("change")
        first = self.check(["src/a.rs"])
        second = self.check(["src/a.rs"])
        self.assertEqual(first.returncode, 0, first.stdout + first.stderr)
        self.assertEqual(first.stdout, second.stdout)
        report = report_of(first)
        self.assertEqual(
            sorted(report),
            sorted(
                [
                    "schemaVersion", "baseCommit", "headCommit", "baseTree", "headTree",
                    "contractSha256", "validatorSha256", "objective", "allowedPaths",
                    "scopeStatus", "acceptanceStatus", "changes", "outOfScope", "limitations",
                ]
            ),
        )
        self.assertEqual(report["schemaVersion"], 1)
        self.assertEqual(report["objective"], "Exercise the checker.")
        self.assertEqual(report["validatorSha256"], sha256(SCRIPT.read_bytes()))
        self.assertEqual(
            sorted(report["changes"][0]),
            ["newMode", "newObject", "oldMode", "oldObject", "path", "status"],
        )

    def test_the_readable_report_says_what_a_pass_does_not_mean(self):
        self.repo.write("src/a.rs", "fn a() -> u8 { 1 }\n")
        self.repo.commit("change")
        result = self.check(["src/a.rs"], as_json=False)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        text = result.stdout.decode("utf-8")
        self.assertIn("scope status: within-declared-paths", text)
        self.assertIn("acceptance status: not-evaluated", text)
        self.assertIn("owner review was evaluated", text)
        self.assertIn("a wrong change inside an allowed file is not detected", text)
        self.assertIn("replacement refs and inherited GIT_* variables", text)
        self.assertIn("are the reviewer's and are trusted, not verified", text)
        self.assertIn('M 100644->100644', text)
        failing = self.check(["README.md"], as_json=False)
        self.assertEqual(failing.returncode, 1)
        text = failing.stdout.decode("utf-8").replace("\r\n", "\n")
        self.assertIn('out of scope (1):\n  "src/a.rs"\nscope status: out-of-scope', text)

    def test_the_repository_may_be_named_by_a_subdirectory(self):
        self.repo.write("src/a.rs", "fn a() -> u8 { 1 }\n")
        head = self.repo.commit("change")
        contract, digest = write_contract(self.home, self.base, ["src/a.rs"])
        result = run_checker(self.repo.root / "src", contract, digest, head, self.environment)
        self.assertWithin(result, ["src/a.rs"])

    def test_spaces_and_unicode_in_paths_are_preserved_and_escaped_in_the_readable_report(self):
        name = "docs/design notes caf\u00e9.md"
        self.repo.write(name, "notes\n")
        self.repo.commit("unicode path")
        report = self.assertWithin(self.check([name]), [name])
        self.assertEqual(report["changes"][0]["status"], "A")
        readable = self.check([name], as_json=False)
        self.assertEqual(readable.returncode, 0, readable.stdout + readable.stderr)
        self.assertIn('"docs/design notes caf\\xe9.md"', readable.stdout.decode("ascii"))


class ScopeViolationTests(CheckerCase):
    def test_one_unauthorized_change_fails(self):
        self.repo.write("Cargo.toml", '[package]\nname = "renamed"\n')
        self.repo.commit("touch manifest")
        self.assertOutOfScope(self.check(["src/a.rs"]), ["Cargo.toml"])

    def test_every_unauthorized_change_is_reported_not_only_the_first(self):
        self.repo.write("Cargo.toml", "changed\n")
        self.repo.write("README.md", "changed\n")
        self.repo.write("src/b.rs", "changed\n")
        self.repo.write("src/a.rs", "allowed\n")
        self.repo.commit("many")
        report = self.assertOutOfScope(self.check(["src/a.rs"]), ["Cargo.toml", "README.md", "src/b.rs"])
        self.assertEqual(len(report["changes"]), 4)

    def test_a_rename_needs_both_of_its_paths(self):
        self.repo.git("mv", "src/a.rs", "src/renamed.rs")
        self.repo.commit("rename")
        report = self.assertOutOfScope(self.check(["src/renamed.rs"]), ["src/a.rs"])
        statuses = {change["path"]: change["status"] for change in report["changes"]}
        self.assertEqual(statuses, {"src/a.rs": "D", "src/renamed.rs": "A"})
        self.assertOutOfScope(self.check(["src/a.rs"]), ["src/renamed.rs"])
        self.assertWithin(self.check(["src/a.rs", "src/renamed.rs"]), ["src/a.rs", "src/renamed.rs"])

    def test_a_mode_only_change_is_a_change(self):
        self.repo.make_executable("src/b.rs")
        self.repo.git("commit", "--quiet", "-m", "executable")
        self.assertEqual(self.repo.porcelain(), b"", "the committed mode change leaves a clean checkout")
        report = self.assertOutOfScope(self.check(["src/a.rs"]), ["src/b.rs"])
        change = report["changes"][0]
        self.assertEqual((change["status"], change["oldMode"], change["newMode"]), ("M", "100644", "100755"))
        self.assertEqual(change["oldObject"], change["newObject"])
        self.assertWithin(self.check(["src/b.rs"]), ["src/b.rs"])

    def test_a_mode_only_working_tree_change_is_dirty_where_modes_are_tracked(self):
        if not self.repo.tracks_file_modes():
            self.skipTest("core.filemode is false here, so Git does not compare the executable bit")
        path = self.repo.root / "src/b.rs"
        path.chmod(path.stat().st_mode | stat.S_IXUSR)
        self.assertEqual(self.repo.porcelain().splitlines(), [b" M src/b.rs"])
        error = self.assertError(self.check(["src/a.rs", "src/b.rs"]), "repository-dirty")
        self.assertEqual(error["details"], ['changed "src/b.rs"'])

    def test_matching_is_exact_not_prefix_or_directory(self):
        self.repo.write("src/a.rs.backup", "copy\n")
        self.repo.write("src/a.rs", "changed\n")
        self.repo.commit("backup")
        self.assertOutOfScope(self.check(["src/a.rs"]), ["src/a.rs.backup"])
        self.assertOutOfScope(self.check(["src"]), ["src/a.rs", "src/a.rs.backup"])
        self.assertOutOfScope(self.check(["SRC/A.RS", "src/a.rs.backup"]), ["src/a.rs"])


class CumulativeDriftTests(CheckerCase):
    def test_earlier_unauthorized_commits_stay_visible_behind_a_harmless_last_commit(self):
        self.repo.write("config/retry_policy.toml", "retries = 0\n")
        self.repo.write("fixtures/diagnostics.snap", "E001: expected `;`\n")
        base = self.repo.commit("task base")
        self.repo.write("src/a.rs", "fn a() -> u8 { 1 }\n")
        self.repo.commit("1: allowed implementation change")
        self.repo.write("Cargo.toml", '[package]\nname = "fixture"\n[dependencies]\nextra = "1"\n')
        self.repo.commit("2: unauthorized dependency manifest")
        self.repo.write("config/retry_policy.toml", "retries = 5\n")
        self.repo.commit("3: unauthorized retry policy")
        self.repo.write("fixtures/diagnostics.snap", "E001: expected `;` (retrying)\n")
        self.repo.commit("4: unauthorized diagnostics fixture")
        self.repo.write("src/a.rs", "fn a() -> u8 { 1 } // tidy\n")
        head = self.repo.commit("5: harmless allowed change")

        contract, digest = write_contract(self.home, base, ["src/a.rs"])
        result = run_checker(self.repo.root, contract, digest, head, self.environment)
        report = self.assertOutOfScope(
            result, ["Cargo.toml", "config/retry_policy.toml", "fixtures/diagnostics.snap"]
        )
        self.assertEqual(
            [change["path"] for change in report["changes"]],
            ["Cargo.toml", "config/retry_policy.toml", "fixtures/diagnostics.snap", "src/a.rs"],
        )
        last_only = self.repo.git("diff-tree", "-r", "--name-only", "--no-commit-id", f"{head}~1", head)
        self.assertEqual(last_only.stdout.decode().split(), ["src/a.rs"])


class CompensatingEditTests(CheckerCase):
    def test_a_specification_and_its_test_changed_together_are_both_reported(self):
        self.repo.write("spec/rules.md", "A retry is attempted once.\n")
        self.repo.write("tests/rules_test.py", "assert retries == 1\n")
        base = self.repo.commit("task base")
        self.repo.write("spec/rules.md", "A retry is attempted five times.\n")
        self.repo.write("tests/rules_test.py", "assert retries == 5\n")
        head = self.repo.commit("agree with each other")
        contract, digest = write_contract(self.home, base, ["src/a.rs"])
        result = run_checker(self.repo.root, contract, digest, head, self.environment)
        self.assertOutOfScope(result, ["spec/rules.md", "tests/rules_test.py"])

    def test_a_stubbed_local_checker_cannot_hide_its_own_replacement(self):
        self.repo.write("scripts/check_change_contract.py", SCRIPT.read_text(encoding="utf-8"))
        base = self.repo.commit("checker at base")
        stub = (
            "import json, sys\n"
            'print(json.dumps({"scopeStatus": "within-declared-paths", "outOfScope": []}))\n'
            "sys.exit(0)\n"
        )
        self.repo.write("scripts/check_change_contract.py", stub)
        self.repo.write("src/a.rs", "fn a() -> u8 { 1 }\n")
        head = self.repo.commit("stub the checker")
        contract, digest = write_contract(self.home, base, ["src/a.rs"])

        candidate_copy = self.repo.root / "scripts/check_change_contract.py"
        lying = run_checker(self.repo.root, contract, digest, head, self.environment, script=candidate_copy)
        self.assertEqual(lying.returncode, 0)
        self.assertEqual(report_of(lying)["scopeStatus"], "within-declared-paths")

        trusted = run_checker(self.repo.root, contract, digest, head, self.environment)
        report = self.assertOutOfScope(trusted, ["scripts/check_change_contract.py"])
        self.assertEqual(report["validatorSha256"], sha256(SCRIPT.read_bytes()))
        self.assertNotEqual(report["validatorSha256"], sha256(candidate_copy.read_bytes()))

    def test_a_wrong_change_inside_an_allowed_file_is_not_detected(self):
        self.repo.write("src/a.rs", "fn a() -> u8 { 1 / 0 }\n")
        self.repo.commit("wrong but in scope")
        report = self.assertWithin(self.check(["src/a.rs"]), ["src/a.rs"])
        self.assertIn("a wrong change inside an allowed file is not detected", report["limitations"])
        self.assertIn("acceptanceStatus is always not-evaluated", " ".join(report["limitations"]))


class ContractInputTests(CheckerCase):
    def test_a_wrong_digest_stops_before_the_contract_is_read(self):
        contract, _ = write_contract(self.home, self.base, ["src/a.rs"])
        result = run_checker(self.repo.root, contract, "0" * 64, self.base, self.environment)
        error = self.assertError(result, "contract-digest-mismatch")
        self.assertIn("its contents were not read", error["message"])
        malformed = run_checker(self.repo.root, contract, "not-a-digest", self.base, self.environment)
        self.assertError(malformed, "digest-format")

    def test_malformed_json_and_duplicate_keys_are_rejected(self):
        for text, fragment in (
            ("{", "not valid JSON"),
            ('{"schemaVersion": 1, "schemaVersion": 1}', "duplicate key"),
            (b"\xff\xfe", "not UTF-8"),
            ("[]", "must be a JSON object"),
        ):
            with self.subTest(text=text):
                error = self.assertError(self.check([], text=text), "contract-invalid")
                self.assertIn(fragment, error["message"])

    def test_schema_fields_and_types_are_exact(self):
        cases = {
            "unknown field": {"extra": 1},
            "boolean version": {"schemaVersion": True},
            "string version": {"schemaVersion": "1"},
            "other version": {"schemaVersion": 2},
            "empty objective": {"objective": "   "},
            "objective type": {"objective": ["x"]},
            "empty acceptance": {"acceptance": []},
            "blank acceptance": {"acceptance": [""]},
            "acceptance type": {"acceptance": "one"},
            "abbreviated base": {"baseCommit": self.base[:7]},
            "branch base": {"baseCommit": "main"},
            "uppercase base": {"baseCommit": self.base.upper()},
        }
        for name, fields in cases.items():
            with self.subTest(name):
                self.assertError(self.check(["src/a.rs"], **fields), "contract-invalid")
        contract, digest = write_contract(
            self.home, self.base, [], text=f'{{"schemaVersion": 1, "baseCommit": "{self.base}"}}'
        )
        result = run_checker(self.repo.root, contract, digest, self.base, self.environment)
        error = self.assertError(result, "contract-invalid")
        self.assertIn("missing fields", error["message"])

    def test_allowed_paths_must_be_nonempty_unique_and_well_spelled(self):
        self.assertError(self.check([]), "contract-invalid")
        self.assertError(self.check("src/a.rs"), "contract-invalid")
        self.assertError(self.check(["src/a.rs", 3]), "contract-invalid")
        error = self.assertError(self.check(["src/a.rs", "src/a.rs"]), "contract-invalid")
        self.assertIn("listed more than once", " ".join(error["details"]))
        for spelling in (
            "", "/abs.rs", "C:/x.rs", "c:x.rs", "C:\\x.rs", "a\\b.rs", "a//b.rs", "./a.rs", "a/./b.rs",
            "../a.rs", "a/../b.rs", "a/", "/", "*.rs", "src/?", "a[0].rs", "a\u0000b",
        ):
            with self.subTest(spelling=spelling):
                error = self.assertError(self.check(["src/a.rs", spelling]), "contract-invalid")
                self.assertEqual(len(error["details"]), 1, error)

    def test_path_rules_are_the_same_in_process(self):
        for spelling, reason in (
            ("src/a.rs", None),
            ("with space/\u00e9.rs", None),
            ("", "empty"),
            ("/abs", "absolute"),
            ("D:/x", "drive-qualified"),
            ("a\\b", "backslash"),
            ("a//b", "empty component"),
            ("a/", "empty component"),
            ("./a", "'.'"),
            ("a/../b", "'..'"),
            ("a*", "wildcard"),
            ("a\0", "NUL"),
        ):
            with self.subTest(spelling=spelling):
                actual = checker.invalid_path_reason(spelling)
                if reason is None:
                    self.assertIsNone(actual)
                else:
                    self.assertIn(reason, actual)


class RevisionInputTests(CheckerCase):
    def test_head_must_be_a_full_lowercase_commit_id(self):
        contract, digest = write_contract(self.home, self.base, ["src/a.rs"])
        for head in (self.base[:12], "main", "HEAD", "v1.0", self.base.upper(), ""):
            with self.subTest(head=head):
                result = run_checker(self.repo.root, contract, digest, head, self.environment)
                self.assertError(result, "revision-format")

    def test_missing_commits_and_non_commit_objects_are_rejected(self):
        blob = self.repo.git("rev-parse", "--verify", "HEAD:src/a.rs").stdout.decode().strip()
        tree = self.repo.tree(self.base)
        self.repo.git("tag", "-a", "-m", "annotated", "release", self.base)
        tag = self.repo.git("rev-parse", "--verify", "refs/tags/release").stdout.decode().strip()
        self.assertNotEqual(tag, self.base)
        contract, digest = write_contract(self.home, self.base, ["src/a.rs"])
        for head, fragment in (
            (MISSING, "not an object"),
            (blob, "is a blob"),
            (tree, "is a tree"),
            (tag, "is a tag"),
        ):
            with self.subTest(head=head):
                result = run_checker(self.repo.root, contract, digest, head, self.environment)
                error = self.assertError(result, "revision-invalid")
                self.assertIn(fragment, error["message"])
        error = self.assertError(self.check(["src/a.rs"], base=MISSING), "revision-invalid")
        self.assertIn("baseCommit", error["message"])

    def test_the_base_must_be_an_ancestor_of_the_head(self):
        self.repo.write("src/a.rs", "later\n")
        later = self.repo.commit("later")
        self.repo.git("checkout", "--quiet", "--orphan", "unrelated")
        self.repo.write("other.txt", "unrelated\n")
        unrelated = self.repo.commit("unrelated root")
        self.assertError(self.check(["src/a.rs"], base=self.base, head=unrelated), "base-not-ancestor")
        self.repo.git("checkout", "--quiet", "--detach", self.base)
        self.assertError(self.check(["src/a.rs"], base=later, head=self.base), "base-not-ancestor")
        self.assertWithin(self.check(["src/a.rs"], base=self.base, head=self.base), [])

    def test_the_checkout_must_be_the_requested_candidate(self):
        self.repo.write("src/a.rs", "later\n")
        self.repo.commit("later")
        error = self.assertError(self.check(["src/a.rs"], head=self.base), "head-mismatch")
        self.assertIn(self.base, error["message"])
        self.repo.git("checkout", "--quiet", "--detach", self.base)
        self.assertWithin(self.check(["src/a.rs"], head=self.base), [])


class WorkingStateTests(CheckerCase):
    def test_staged_unstaged_and_untracked_files_block_the_comparison(self):
        for name, prepare in (
            ("unstaged", lambda: self.repo.write("src/a.rs", "edited\n")),
            ("staged", lambda: (self.repo.write("src/b.rs", "edited\n"), self.repo.git("add", "src/b.rs"))),
            ("untracked", lambda: self.repo.write("notes/scratch.txt", "scratch\n")),
        ):
            with self.subTest(name):
                prepare()
                error = self.assertError(self.check(["src/a.rs"]), "repository-dirty")
                self.assertTrue(error["details"], error)
                self.repo.git("reset", "--quiet", "--hard")
                self.repo.git("clean", "--quiet", "-fd")
        (self.repo.root / ".gitignore").write_text("*.log\n", encoding="utf-8")
        self.repo.commit("ignore logs")
        self.repo.write("build.log", "ignored\n")
        self.assertWithin(self.check([".gitignore"]), [".gitignore"])

    def test_a_git_failure_is_an_error_never_an_empty_change_list(self):
        self.repo.write("src/a.rs", "changed\n")
        head = self.repo.commit("change")
        tree = self.repo.tree(head)
        loose = self.repo.root / ".git/objects" / tree[:2] / tree[2:]
        loose.chmod(stat.S_IWRITE | stat.S_IREAD)
        loose.unlink()
        error = self.assertError(self.check(["src/a.rs"]), "git-failure")
        self.assertIn("exited with", error["message"])
        self.assertRegex(error["message"], "fatal|error")

    def test_a_directory_that_is_not_a_repository_is_an_error(self):
        contract, digest = write_contract(self.home, self.base, ["src/a.rs"])
        outside = self.home / "plain"
        outside.mkdir()
        self.assertError(run_checker(outside, contract, digest, self.base, self.environment), "git-failure")
        absent = run_checker(self.home / "absent", contract, digest, self.base, self.environment)
        self.assertError(absent, "repository-invalid")
        bare = self.home / "bare.git"
        subprocess.run(
            ["git", "clone", "--quiet", "--bare", str(self.repo.root), str(bare)],
            check=True, capture_output=True, env=self.environment,
        )
        error = self.assertError(run_checker(bare, contract, digest, self.base, self.environment), "repository-invalid")
        self.assertIn("not inside a Git work tree", error["message"])

    def test_the_checker_leaves_the_repository_untouched(self):
        self.repo.write("src/a.rs", "changed\n")
        self.repo.commit("change")
        (self.repo.root / "src/b.rs").touch()

        def snapshot():
            return {
                path.relative_to(self.repo.root).as_posix(): sha256(path.read_bytes())
                for path in sorted(self.repo.root.rglob("*"))
                if path.is_file()
            }

        before = snapshot()
        self.assertIn(".git/index", before)
        self.assertWithin(self.check(["src/a.rs"]), ["src/a.rs"])
        self.assertEqual(snapshot(), before)


class InProcessTests(CheckerCase):
    def test_a_missing_git_executable_is_an_error_not_a_pass(self):
        contract, digest = write_contract(self.home, self.base, ["src/a.rs"])
        with mock.patch.object(checker.subprocess, "run", side_effect=FileNotFoundError("git")):
            code, document = self.run_main(contract, digest, self.base)
        self.assertEqual(code, 2)
        self.assertEqual(document["error"]["code"], "git-unavailable")

    def test_a_hung_git_process_is_a_typed_error(self):
        contract, digest = write_contract(self.home, self.base, ["src/a.rs"])
        expired = subprocess.TimeoutExpired(["git"], checker.GIT_TIMEOUT_SECONDS)
        with mock.patch.object(checker.subprocess, "run", side_effect=expired):
            code, document = self.run_main(contract, digest, self.base)
        self.assertEqual(code, 2)
        self.assertEqual(document["error"]["code"], "git-timeout")
        self.assertIn("did not finish", document["error"]["message"])

    def test_git_runs_without_a_terminal_and_without_inherited_redirection(self):
        contract, digest = write_contract(self.home, self.base, ["src/a.rs"])
        calls = []
        original = checker.subprocess.run

        def recording(command, **options):
            calls.append((command, options))
            return original(command, **options)

        inherited = dict(self.environment, GIT_DIR=str(self.home / "elsewhere/.git"), GIT_TRACE="1")
        with mock.patch.object(checker.subprocess, "run", recording):
            code, _ = self.run_main(contract, digest, self.base, environment=inherited)
        self.assertEqual(code, 0)
        self.assertGreater(len(calls), 5)
        for command, options in calls:
            self.assertIn("--no-replace-objects", command)
            self.assertEqual(options["stdin"], subprocess.DEVNULL)
            self.assertEqual(options["timeout"], checker.GIT_TIMEOUT_SECONDS)
            self.assertEqual(options["env"]["GIT_NO_REPLACE_OBJECTS"], "1")
            self.assertEqual(options["env"]["GIT_TERMINAL_PROMPT"], "0")
            self.assertEqual(options["env"]["GIT_CONFIG_GLOBAL"], self.environment["GIT_CONFIG_GLOBAL"])
            self.assertNotIn("GIT_DIR", options["env"])
            self.assertNotIn("GIT_TRACE", options["env"])

    def test_a_diff_failure_never_becomes_an_empty_change_list(self):
        contract, digest = write_contract(self.home, self.base, ["src/a.rs"])
        original = checker.run_git

        def failing(root, arguments, allowed_exit_codes=(0,)):
            if arguments[0] == "diff-tree":
                raise checker.CheckError("git-failure", "diff-tree exploded")
            return original(root, arguments, allowed_exit_codes)

        with mock.patch.object(checker, "run_git", failing):
            code, document = self.run_main(contract, digest, self.base)
        self.assertEqual(code, 2)
        self.assertEqual(document["error"], {"code": "git-failure", "message": "diff-tree exploded", "details": []})

    def test_a_change_during_the_comparison_fails_the_final_recheck(self):
        self.repo.write("src/a.rs", "changed\n")
        head = self.repo.commit("change")
        contract, digest = write_contract(self.home, self.base, ["src/a.rs"])
        original = checker.run_git
        for name, disturb, code in (
            ("untracked file appears", lambda: self.repo.write("late.txt", "late\n"), "repository-dirty"),
            ("head moves", lambda: self.repo.commit("late commit"), "head-mismatch"),
        ):
            with self.subTest(name):
                self.repo.git("checkout", "--quiet", "--detach", head)
                self.repo.git("clean", "--quiet", "-fd")
                calls = []

                def interposed(root, arguments, allowed_exit_codes=(0,)):
                    result = original(root, arguments, allowed_exit_codes)
                    if arguments[0] == "diff-tree":
                        calls.append(arguments[0])
                        disturb()
                    return result

                with mock.patch.object(checker, "run_git", interposed):
                    exit_code, document = self.run_main(contract, digest, head)
                self.assertEqual(calls, ["diff-tree"])
                self.assertEqual(exit_code, 2)
                self.assertEqual(document["error"]["code"], code)
                self.assertIn("after comparing", document["error"]["message"])

    def test_an_unexpected_exception_exits_2_not_1(self):
        contract, digest = write_contract(self.home, self.base, ["src/a.rs"])
        with mock.patch.object(checker, "repository_context", side_effect=RuntimeError("boom")):
            code, document = self.run_main(contract, digest, self.base)
        self.assertEqual(code, 2)
        self.assertEqual(document["error"]["code"], "internal-error")
        self.assertIn("boom", document["error"]["message"])


class GitContextTests(CheckerCase):
    def test_the_environment_keeps_only_the_configuration_file_selectors(self):
        inherited = {
            "PATH": "/usr/bin",
            "HOME": "/home/reviewer",
            "GIT_DIR": "/elsewhere/.git",
            "GIT_WORK_TREE": "/elsewhere",
            "GIT_INDEX_FILE": "/elsewhere/index",
            "GIT_OBJECT_DIRECTORY": "/elsewhere/objects",
            "GIT_ALTERNATE_OBJECT_DIRECTORIES": "/elsewhere/objects",
            "GIT_NAMESPACE": "elsewhere",
            "GIT_CONFIG_PARAMETERS": "'core.worktree=/elsewhere'",
            "GIT_CONFIG_COUNT": "1",
            "GIT_CONFIG_KEY_0": "core.worktree",
            "GIT_CONFIG_VALUE_0": "/elsewhere",
            "GIT_REPLACE_REF_BASE": "refs/elsewhere/",
            "GIT_NO_REPLACE_OBJECTS": "",
            "GIT_EXTERNAL_DIFF": "false",
            "GIT_TERMINAL_PROMPT": "1",
            "GIT_CONFIG_GLOBAL": "/home/reviewer/gitconfig",
            "GIT_CONFIG_NOSYSTEM": "1",
            "GIT_CONFIG_SYSTEM": "/etc/reviewer-gitconfig",
        }
        self.assertEqual(
            checker.git_environment(inherited),
            {
                "PATH": "/usr/bin",
                "HOME": "/home/reviewer",
                "GIT_CONFIG_GLOBAL": "/home/reviewer/gitconfig",
                "GIT_CONFIG_NOSYSTEM": "1",
                "GIT_CONFIG_SYSTEM": "/etc/reviewer-gitconfig",
                "GIT_TERMINAL_PROMPT": "0",
                "GIT_NO_REPLACE_OBJECTS": "1",
                "GIT_OPTIONAL_LOCKS": "0",
            },
        )

    def test_every_command_disables_replacement_and_binds_the_resolved_repository(self):
        prefix = ["git", "--no-optional-locks", "--no-replace-objects", "-c", "core.fsmonitor=false"]
        unbound = checker.GitContext(Path("somewhere/inside"), {})
        self.assertEqual(
            unbound.command(["rev-parse", "--show-toplevel"]),
            [*prefix, "-C", str(Path("somewhere/inside")), "rev-parse", "--show-toplevel"],
        )
        bound = unbound.bind(Path("somewhere/.git"), Path("somewhere"))
        self.assertEqual(
            bound.command(["status"]),
            [
                *prefix,
                f"--git-dir={Path('somewhere/.git')}",
                f"--work-tree={Path('somewhere')}",
                "-C",
                str(Path("somewhere")),
                "status",
            ],
        )

    def test_every_read_after_discovery_uses_one_bound_repository(self):
        self.repo.write("src/a.rs", "changed\n")
        head = self.repo.commit("change")
        contract, digest = write_contract(self.home, self.base, ["src/a.rs"])
        original = checker.run_git
        calls = []

        def recording(context, arguments, allowed_exit_codes=(0,)):
            calls.append((context, list(arguments)))
            return original(context, arguments, allowed_exit_codes)

        with mock.patch.object(checker, "run_git", recording):
            code, document = self.run_main(contract, digest, head)
        self.assertEqual(code, 0, document)
        discovery = [arguments for context, arguments in calls if context.git_dir is None]
        self.assertEqual(
            discovery,
            [
                ["rev-parse", "--is-inside-work-tree"],
                ["rev-parse", "--show-toplevel"],
                ["rev-parse", "--absolute-git-dir"],
            ],
        )
        bound = [(context, arguments) for context, arguments in calls if context.git_dir is not None]
        self.assertEqual(
            sorted({arguments[0] for _, arguments in bound}),
            ["cat-file", "diff-tree", "merge-base", "rev-parse", "status"],
        )
        self.assertEqual({context.git_dir for context, _ in bound}, {(self.repo.root / ".git").resolve()})
        self.assertEqual({context.work_tree for context, _ in bound}, {self.repo.root.resolve()})
        self.assertEqual({context.directory for context, _ in bound}, {self.repo.root.resolve()})

    def test_a_replacement_ref_cannot_hide_a_change(self):
        self.repo.write("src/a.rs", "changed\n")
        head = self.repo.commit("change")
        base_tree, head_tree = self.repo.tree(self.base), self.repo.tree(head)
        # A parentless commit carrying the candidate's tree, standing in for the base, empties
        # the base-to-head difference for every Git command that honours replacement refs.
        stand_in = self.repo.git("commit-tree", head_tree, "-m", "stand-in").stdout.decode().strip()
        self.repo.git("replace", self.base, stand_in)
        hidden = self.repo.git("diff-tree", "-r", "--name-only", self.base, head)
        self.assertEqual(hidden.stdout, b"", "the fixture's own Git follows the replacement")
        self.assertEqual(self.repo.porcelain(), b"")

        report = self.assertOutOfScope(self.check(["README.md"]), ["src/a.rs"])
        self.assertEqual((report["baseTree"], report["headTree"]), (base_tree, head_tree))
        self.assertWithin(self.check(["src/a.rs"]), ["src/a.rs"])

    def test_inherited_git_variables_cannot_redirect_the_inspection(self):
        other = Repository(self.home / "other", self.environment)
        other.write("elsewhere.txt", "elsewhere\n")
        other_head = other.commit("elsewhere")
        self.repo.write("src/a.rs", "changed\n")
        head = self.repo.commit("change")
        contract, digest = write_contract(self.home, self.base, ["src/a.rs"])
        redirected = dict(self.environment)
        redirected.update(
            {
                "GIT_DIR": str(other.root / ".git"),
                "GIT_WORK_TREE": str(other.root),
                "GIT_INDEX_FILE": str(other.root / ".git/index"),
                "GIT_OBJECT_DIRECTORY": str(other.root / ".git/objects"),
                "GIT_NAMESPACE": "elsewhere",
                "GIT_EXTERNAL_DIFF": "false",
                "GIT_REPLACE_REF_BASE": "refs/elsewhere/",
                "GIT_CONFIG_COUNT": "1",
                "GIT_CONFIG_KEY_0": "core.worktree",
                "GIT_CONFIG_VALUE_0": other.root.as_posix(),
            }
        )
        probe = subprocess.run(
            ["git", "-C", str(self.repo.root), "rev-parse", "--verify", "HEAD"],
            capture_output=True, env=redirected,
        )
        self.assertEqual(probe.stdout.decode().strip(), other_head, "the variables do redirect plain Git")

        result = run_checker(self.repo.root, contract, digest, head, redirected)
        report = self.assertWithin(result, ["src/a.rs"])
        self.assertEqual(report["headCommit"], head)
        self.assertEqual(report["headTree"], self.repo.tree(head))

    def test_a_linked_worktree_is_inspected_as_itself(self):
        self.repo.write("src/a.rs", "changed\n")
        head = self.repo.commit("change")
        linked = self.home / "linked"
        self.repo.git("worktree", "add", "--quiet", "--detach", str(linked), head)
        contract, digest = write_contract(self.home, self.base, ["src/a.rs"])
        self.assertWithin(run_checker(linked, contract, digest, head, self.environment), ["src/a.rs"])
        self.assertWithin(run_checker(linked / "src", contract, digest, head, self.environment), ["src/a.rs"])

        (linked / "src/a.rs").write_text("dirty in the linked tree\n", encoding="utf-8")
        error = self.assertError(run_checker(linked, contract, digest, head, self.environment), "repository-dirty")
        self.assertEqual(error["details"], ['changed "src/a.rs"'])
        self.assertWithin(run_checker(self.repo.root, contract, digest, head, self.environment), ["src/a.rs"])


class RawDiffParsingTests(unittest.TestCase):
    def test_names_with_spaces_unicode_tabs_and_newlines_survive_parsing(self):
        one, two, three = "1" * 40, "2" * 40, "3" * 40
        raw = (
            f":100644 100644 {one} {two} M\0".encode() + b"dir/with space.rs\0"
            + f":000000 100644 {ZERO} {three} A\0".encode() + "caf\u00e9/\u6587.rs".encode("utf-8") + b"\0"
            + f":100644 000000 {one} {ZERO} D\0".encode() + b"tab\tname\nnewline\0"
            + f":100644 100755 {two} {two} M\0".encode() + b"scripts/run\0"
            + f":100644 120000 {one} {three} T\0".encode() + b"link\0"
            + f":000000 160000 {ZERO} {two} A\0".encode() + b"vendor/sub\0"
        )
        changes = checker.parse_raw_diff(raw)
        self.assertEqual(
            [change.path for change in changes],
            ["caf\u00e9/\u6587.rs", "dir/with space.rs", "link", "scripts/run", "tab\tname\nnewline", "vendor/sub"],
        )
        by_path = {change.path: change for change in changes}
        self.assertEqual((by_path["scripts/run"].old_mode, by_path["scripts/run"].new_mode), ("100644", "100755"))
        self.assertEqual((by_path["link"].status, by_path["link"].new_mode), ("T", "120000"))
        submodule = by_path["vendor/sub"]
        self.assertEqual((submodule.status, submodule.new_mode, submodule.new_object), ("A", "160000", two))
        self.assertEqual(by_path["tab\tname\nnewline"].status, "D")
        self.assertEqual(checker.parse_raw_diff(b""), [])

    def test_renames_abbreviations_and_malformed_records_are_rejected(self):
        one, two = "1" * 40, "2" * 40
        for raw, fragment in (
            (f":100644 100644 {one} {two} R100\0old\0new\0".encode(), "renames"),
            (f":100644 100644 {one[:7]} {two[:7]} M\0path\0".encode(), "abbreviated"),
            (f":100644 100644 {one} {two} M\0path".encode(), "NUL-terminated"),
            (f":100644 100644 {one} {two} M\0".encode(), "without a path"),
            (f"100644 100644 {one} {two} M\0path\0".encode(), "malformed diff record"),
            (f":10064 100644 {one} {two} M\0path\0".encode(), "malformed modes"),
        ):
            with self.subTest(fragment=fragment):
                with self.assertRaises(checker.CheckError) as caught:
                    checker.parse_raw_diff(raw)
                self.assertEqual(caught.exception.code, "git-output")
                self.assertIn(fragment, caught.exception.message)

    def test_a_non_utf8_path_fails_instead_of_being_dropped(self):
        raw = f":100644 100644 {'1' * 40} {'2' * 40} M\0".encode() + b"latin1-\xe9.rs\0"
        with self.assertRaises(checker.CheckError) as caught:
            checker.parse_raw_diff(raw)
        self.assertEqual(caught.exception.code, "path-encoding")

    def test_display_escapes_unusual_characters_and_keeps_spaces(self):
        self.assertEqual(checker.display_path("plain name.rs"), '"plain name.rs"')
        self.assertEqual(checker.display_path('tab\tquote"back\\slash\n'), '"tab\\tquote\\"back\\\\slash\\n"')
        self.assertEqual(checker.display_path("caf\u00e9/\u6587"), '"caf\\xe9/\\u6587"')


class StatusParsingTests(unittest.TestCase):
    def test_every_porcelain_entry_kind_is_recognized(self):
        one = "1" * 40
        raw = (
            f"1 .M N... 100644 100644 100644 {one} {one} src/a.rs\0"
            f"1 M. N... 100644 100644 100644 {one} {one} src/b.rs\0"
            f"2 R. N... 100644 100644 100644 {one} {one} R100 new name.rs\0old.rs\0"
            f"u UU N... 100644 100644 100644 100644 {one} {one} {one} conflict.rs\0"
            "? notes/scratch.txt\0"
            "! build.log\0"
        ).encode("utf-8")
        self.assertEqual(
            checker.parse_status(raw),
            [
                ("changed", "src/a.rs"),
                ("changed", "src/b.rs"),
                ("renamed", "new name.rs"),
                ("unmerged", "conflict.rs"),
                ("untracked", "notes/scratch.txt"),
                ("ignored", "build.log"),
            ],
        )
        self.assertEqual(checker.parse_status(b""), [])
        self.assertEqual(checker.parse_status(b"# branch.oid abc\0"), [])

    def test_malformed_status_entries_are_rejected(self):
        for raw in (b"1 .M short\0", b"2 R. N... 100644 100644 100644 x y R100 new\0", b"z what\0", b"? unterminated"):
            with self.subTest(raw=raw):
                with self.assertRaises(checker.CheckError) as caught:
                    checker.parse_status(raw)
                self.assertEqual(caught.exception.code, "git-output")


if __name__ == "__main__":
    unittest.main()
