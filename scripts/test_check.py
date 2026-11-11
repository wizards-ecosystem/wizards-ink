import json
import subprocess
import tomllib
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

import check

CLIPPY_WIZC = ("cargo", "clippy", "-p", "wizc", "--all-targets", "--locked", "--", "-D", "warnings")
FMT = ("cargo", "fmt", "--all", "--", "--check")


def tree(root: Path, *files: str) -> None:
    for name in files:
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text("x\n", encoding="utf-8")


def repo(root: Path) -> None:
    tree(root, "README.md")
    (root / ".gitignore").write_text("/target/\n", encoding="utf-8")
    for args in (
        ("init", "-q"),
        ("add", "-A"),
        ("-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "base"),
    ):
        subprocess.run(["git", *args], cwd=root, check=True, capture_output=True)


class ModuleTests(unittest.TestCase):
    def test_source_files_map_to_module_paths(self):
        self.assertEqual(check.module_of(["check", "infer", "walk.rs"]), "check::infer::walk")
        self.assertEqual(check.module_of(["lib.rs"]), None)
        self.assertEqual(check.module_of(["main.rs"]), None)
        self.assertEqual(check.module_of(["prelude.wzi"]), None)


class PlanTests(unittest.TestCase):
    def setUp(self):
        self.temp = TemporaryDirectory()
        self.root = Path(self.temp.name)
        tree(
            self.root,
            "crates/wizc/src/lib.rs",
            "crates/wzi/src/main.rs",
            "crates/wizc/tests/support/mod.rs",
            "crates/wizc/tests/vm.rs",
            "crates/wzi/tests/cli/main.rs",
            "scripts/test_lanes.py",
        )

    def tearDown(self):
        self.temp.cleanup()

    def plan(self, *paths):
        return check.commit_plan(list(paths), self.root)

    def test_a_module_change_runs_only_that_module(self):
        self.assertEqual(
            self.plan("crates/wizc/src/check/infer/walk.rs"),
            [
                FMT,
                CLIPPY_WIZC,
                ("cargo", "test", "-p", "wizc", "--lib", "--locked", "--", "check::infer::walk"),
            ],
        )

    def test_the_crate_root_runs_the_whole_library(self):
        self.assertIn(("cargo", "test", "-p", "wizc", "--lib", "--locked"), self.plan("crates/wizc/src/lib.rs"))

    def test_a_binary_crate_runs_its_binary_tests(self):
        self.assertIn(("cargo", "test", "-p", "wzi", "--bins", "--locked"), self.plan("crates/wzi/src/lsp.rs"))

    def test_integration_targets_are_named(self):
        plan = self.plan("crates/wizc/tests/vm.rs", "crates/wzi/tests/cli/helpers.rs")
        self.assertIn(("cargo", "test", "-p", "wizc", "--locked", "--test", "vm"), plan)
        self.assertIn(("cargo", "test", "-p", "wzi", "--locked", "--test", "cli"), plan)

    def test_shared_test_support_runs_every_integration_target(self):
        self.assertIn(
            ("cargo", "test", "-p", "wizc", "--tests", "--locked", *check.skip_args(
                [test for tests in check.MERGE_ONLY_TESTS.values() for test in tests]
            )),
            self.plan("crates/wizc/tests/support/mod.rs"),
        )

    def test_a_fixture_runs_only_the_targets_that_include_it(self):
        tree(self.root, "crates/wizc/tests/fixtures/a.wzi")
        (self.root / "crates/wizc/tests/vm.rs").write_text(
            'const A: &str = include_str!("fixtures/a.wzi");', encoding="utf-8"
        )
        plan = self.plan("crates/wizc/tests/fixtures/a.wzi")
        self.assertIn(("cargo", "test", "-p", "wizc", "--locked", "--test", "vm"), plan)
        self.assertFalse(any("--tests" in argv for argv in plan))

    def test_a_fixture_nothing_includes_runs_every_integration_target(self):
        tree(self.root, "crates/wizc/tests/fixtures/orphan.wzi")
        self.assertTrue(any("--tests" in argv for argv in self.plan("crates/wizc/tests/fixtures/orphan.wzi")))

    def test_merge_only_populations_are_skipped_at_the_commit_tier(self):
        tree(self.root, "crates/wizc/tests/native_agreement.rs")
        plan = self.plan("crates/wizc/tests/native_agreement.rs")
        self.assertIn(
            (
                "cargo", "test", "-p", "wizc", "--locked", "--test", "native_agreement", "--",
                "--skip", "every_corpus_program_compiles_natively",
                "--skip", "every_corpus_program_runs_natively_like_the_vm", "--exact",
            ),
            plan,
        )

    def test_documentation_runs_the_documentation_tests_without_clippy(self):
        plan = self.plan("docs/writing.md")
        self.assertEqual(len(plan), 1)
        self.assertEqual(plan[0][:5], ("cargo", "test", "-p", "wizc", "--locked"))
        for name in check.DOC_TESTS:
            self.assertIn(name, plan[0])

    def test_only_the_root_pages_and_docs_are_documentation(self):
        self.assertEqual(self.plan("crates/wizc/README.md", "site/src/pages/index.astro"), [])
        for path in ("README.md", "STATUS.md", "docs/writing.md"):
            self.assertEqual(self.plan(path)[0][:5], ("cargo", "test", "-p", "wizc", "--locked"))

    def test_a_test_or_crate_that_is_gone_is_not_a_target(self):
        tree(self.root, "crates/wizc/tests/kept.rs")
        plan = self.plan(
            "crates/wizc/tests/gone.rs", "crates/wizc/tests/kept.rs", "crates/old/src/lib.rs"
        )
        self.assertIn(("cargo", "test", "-p", "wizc", "--locked", "--test", "kept"), plan)
        self.assertFalse(any("old" in argv for argv in plan))

    def test_the_roadmap_also_checks_the_lanes(self):
        self.assertEqual(self.plan("ROADMAP.md")[-1], (check.PY, "scripts/lanes.py", "--check"))

    def test_the_lockfile_runs_workspace_clippy_once(self):
        plan = self.plan("Cargo.lock", "crates/wizc/src/vm.rs")
        self.assertIn(("cargo", "clippy", "--all-targets", "--locked", "--", "-D", "warnings"), plan)
        self.assertNotIn(CLIPPY_WIZC, plan)

    def test_a_script_runs_its_own_tests(self):
        expected = (check.PY, "-m", "unittest", "discover", "-s", "scripts", "-p", "test_lanes.py")
        self.assertEqual(self.plan("scripts/lanes.py"), [expected])
        self.assertEqual(self.plan("scripts/test_lanes.py"), [expected])
        self.assertEqual(self.plan("scripts/untested.py"), [])

    def test_an_example_runs_the_corpus(self):
        self.assertEqual(self.plan("examples/v0.1/hello.wzi"), [("cargo", "test", "-p", "wizc", "--locked", "--test", "corpus")])

    def test_an_audit_file_runs_its_pins_and_harness_tests(self):
        harness = (check.PY, "-m", "unittest", "discover", "-s", "evals/leetcode/harness", "-p", "test_*.py")
        pins = ("cargo", "test", "-p", "wizc", "--locked", "--test", "leetcode")
        self.assertEqual(self.plan("evals/leetcode/qualification.json"), [pins, harness])
        self.assertEqual(self.plan("evals/leetcode/problems/lc0001_two_sum.wzi"), [pins, harness])


class MergePlanTests(unittest.TestCase):
    ROOT = Path(__file__).resolve().parent.parent
    WASM_CLIPPY = (
        "cargo", "clippy", "-p", "wizc", "--target", "wasm32-unknown-unknown", "--locked",
        "--", "-D", "warnings",
    )

    def test_the_merge_plan_runs_the_webassembly_clippy_pass_ci_runs(self):
        self.assertIn(self.WASM_CLIPPY, check.MERGE)
        ci = (self.ROOT / ".github" / "workflows" / "ci.yml").read_text(encoding="utf-8")
        self.assertIn(f"- run: {' '.join(self.WASM_CLIPPY)}\n", ci)

    def test_the_merge_plan_follows_what_the_candidate_changes(self):
        build = ("pnpm", "--dir", "site", "build")
        full = list(check.MERGE)
        self.assertEqual(full[0], check.SITE_INSTALL)
        self.assertLess(full.index(check.RELEASE_WZI), full.index(check.EXAMPLES_VERIFY))
        self.assertEqual(check.merge_plan([]), full)
        self.assertLess(full.index(check.RESTORE_EVIDENCE), full.index(check.AUDIT_TESTS))
        self.assertEqual(check.merge_plan(["examples/site/authority.wzi"]), full)
        self.assertEqual(check.merge_plan(["crates/wizc/tests/fixtures/embedded/notes.md"]), full)
        mixed = check.merge_plan(["docs/writing.md", "crates/wizc/src/lib.rs"])
        self.assertIn(check.FULL_TEST, mixed)
        self.assertIn(build, mixed)
        site = check.merge_plan(["site/src/pages/index.astro", "examples/site/expected/authority.txt"])
        self.assertIn(build, site)
        self.assertIn(check.SCRIPT_TESTS, site)
        self.assertNotIn(check.FULL_TEST, site)
        scripts = check.merge_plan(["scripts/lanes.py"])
        self.assertIn(check.SCRIPT_TESTS, scripts)
        self.assertNotIn(build, scripts)

    def test_ci_restores_the_evidence_before_the_harness_tests(self):
        ci = (self.ROOT / ".github" / "workflows" / "ci.yml").read_text(encoding="utf-8")
        restore = "- run: python scripts/restore_evidence.py\n"
        self.assertLess(ci.index(restore), ci.index("discover -s evals/leetcode/harness"))

    def test_the_toolchain_installs_the_target_the_merge_plan_needs(self):
        toolchain = tomllib.loads((self.ROOT / "rust-toolchain.toml").read_text(encoding="utf-8"))
        self.assertIn("wasm32-unknown-unknown", toolchain["toolchain"]["targets"])


class ExecuteTests(unittest.TestCase):
    def setUp(self):
        self.temp = TemporaryDirectory()
        self.root = Path(self.temp.name)
        repo(self.root)
        self.calls = []

    def tearDown(self):
        self.temp.cleanup()

    def runner(self, *codes):
        results = list(codes)

        def run(argv, root):
            self.calls.append(argv)
            result = results.pop(0)
            if isinstance(result, BaseException):
                raise result
            return result

        return run

    def execute(self, run, plan=(("a",), ("b",)), **options):
        return check.execute("commit", list(plan), self.root, run=run, **options)

    def stamps(self):
        return list((self.root / "target" / "check-stamps").glob("*.json"))

    def test_a_pass_is_stamped_and_not_run_again(self):
        self.assertEqual(self.execute(self.runner(0, 0)), 0)
        self.assertEqual(len(self.stamps()), 1)
        self.assertEqual(self.execute(self.runner()), 0)
        self.assertEqual(self.calls, [("a",), ("b",)])

    def test_a_changed_tree_runs_again(self):
        self.execute(self.runner(0, 0))
        tree(self.root, "new.txt")
        self.assertEqual(self.execute(self.runner(0, 0)), 0)
        self.assertEqual(len(self.calls), 4)

    def test_a_failure_stops_and_stamps_nothing(self):
        self.assertEqual(self.execute(self.runner(3, 0)), 1)
        self.assertEqual(self.calls, [("a",)])
        self.assertEqual(self.stamps(), [])

    def test_keep_going_runs_every_check(self):
        self.assertEqual(self.execute(self.runner(3, 0), keep_going=True), 1)
        self.assertEqual(len(self.calls), 2)

    def test_an_interrupt_stamps_nothing(self):
        self.assertEqual(self.execute(self.runner(KeyboardInterrupt())), 130)
        self.assertEqual(self.stamps(), [])

    def test_a_report_binds_a_revision_only_when_clean(self):
        head = subprocess.run(
            ["git", "rev-parse", "HEAD"], cwd=self.root, capture_output=True, text=True
        ).stdout.strip()
        out = Path(self.temp.name) / "target" / "report"
        scope = {"base": head, "changed_paths": ["docs/writing.md"]}
        self.execute(self.runner(0, 0), report=out, scope=scope)
        manifest = json.loads((out / "manifest.json").read_text())
        self.assertEqual(manifest["revision"], head)
        self.assertEqual(manifest["changed_paths"], ["docs/writing.md"])
        tree(self.root, "dirty.txt")
        self.execute(self.runner(1), report=out)
        manifest = json.loads((out / "manifest.json").read_text())
        self.assertIsNone(manifest["revision"])
        self.assertEqual(manifest["status"], "fail")

    def test_a_merge_candidate_reads_tracked_paths_and_both_sides_of_a_rename(self):
        tree(self.root, "HANDOFF.md")
        plan, scope = check.candidate("merge", self.root, "HEAD")
        self.assertEqual(plan, list(check.MERGE))
        self.assertNotIn("kind", scope)
        (self.root / "docs").mkdir()
        subprocess.run(["git", "mv", "README.md", "docs/README.md"], cwd=self.root, check=True)
        plan, scope = check.candidate("merge", self.root, "HEAD")
        self.assertEqual(scope["changed_paths"], ["README.md", "docs/README.md"])
        self.assertEqual(scope["kind"], "merge-scoped")
        self.assertNotIn(check.FULL_TEST, plan)

    def test_an_empty_plan_runs_nothing(self):
        self.assertEqual(self.execute(self.runner(), plan=()), 0)
        self.assertEqual(self.calls, [])


if __name__ == "__main__":
    unittest.main()
