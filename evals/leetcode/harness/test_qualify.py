"""Qualification refuses evidence that no longer describes its claimed sources."""
import copy
import contextlib
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import array_oracles
import compare_arrays
import evidence
import qualify


def process(stdout="", **changes):
    return dict(exit=0, stdout=stdout, stderr="", timeout=False, error=None, panic=False,
                seconds=0.01, **changes)


class QualificationTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.suite = self.root / "evals/leetcode"
        self.family = self.suite / "comparisons/arrays"
        for module in (qualify, compare_arrays):
            self.enterContext(patch.object(module, "REPO", self.root))
            self.enterContext(patch.object(module, "SUITE", self.suite))
        self.enterContext(patch.object(compare_arrays, "ARRAYS", self.family))
        self.enterContext(patch.object(compare_arrays, "FAMILIES", {"arrays": compare_arrays.FAMILIES["arrays"]}))
        self.enterContext(patch.object(compare_arrays, "family_directory", return_value=self.family))
        self.chosen = [dict(problem=1, name="two positions", numbers=[2, 7], parameter=9,
                            domain="original", analytic=None, native_diagnostic=True)]
        oracle = type("Oracle", (), {"cases": lambda _, recipe: self.chosen,
                                     "validate_output": staticmethod(array_oracles.validate_output)})()
        self.enterContext(patch.object(compare_arrays, "family_oracle", return_value=oracle))
        for name in ("compare_arrays.py", "comparison_inputs.py", "array_oracles.py", "evidence.py",
                     "rust_allocation.rs", "run_suite.py"):
            self.write(self.suite / "harness" / name, name)
        for name in ("Cargo.toml", "Cargo.lock", "src/main.rs"):
            self.write(self.family / "observer" / name, name)
        self.json(self.family / "cases.json", {"recipe": "two positions"})
        self.source = self.suite / "problems/lc0001_two_sum.wzi"
        solver = "fn two_sum(xs: List<Int>, target: Int) -> List<Int> {\n    [0, 1]\n}\n"
        self.write(self.source, solver + 'test "two positions" { assert true }\n')
        folder = self.family / "lc0001_two_sum"
        for language, text in {
            "wzi": solver + "fn main() {}\n", "py": "def two_sum(xs, target):\n    return [0, 1]\n",
            "go": "func twoSum(xs []int, target int) []int {\n return []int{0, 1}\n}\n",
            "rs": "fn two_sum(xs: &[i64], target: i64) -> Vec<i64> {\n vec![0, 1]\n}\n",
        }.items():
            self.write(folder / ("main." + language), text)
        prior_review = self.json(self.suite / "results/prior-review.json", {})
        self.row = dict(id=1, directory="lc0001_two_sum", source=self.source.relative_to(self.root).as_posix(),
                        source_sha256=evidence.sha256(self.source), solver="two_sum", statement="https://leetcode.com/problems/two-sum/",
                        prior_reviews=[qualify.binding(prior_review)])
        self.contract = {"problems": [self.row], "original_manifest_sha256": "baseline"}
        self.json(self.family / "contract.json", self.contract)
        self.json(self.suite / "results/manifest-baseline-baseline.json", {})
        self.enterContext(patch.object(compare_arrays, "load_contract", return_value=self.contract))
        self.drivers = {lang: qualify.binding(folder / ("main." + lang)) for lang in ("wzi", "py", "go", "rs")}
        self.bindings = compare_arrays.check_drivers(self.contract)
        self.identity = {"sha256": "current", "files": [{"file": "crates/compiler.rs", "sha256": "current-source"}]}
        self.write(self.root / "crates/compiler.rs", "current-source")
        self.old_identity = {"sha256": "historical", "files": [{"file": "crates/compiler.rs", "sha256": "old-source"}]}
        self.enterContext(patch.object(qualify, "compiler_identity", return_value=self.identity))
        self.json(self.suite / "problems/catalog.json", {"problems": [dict(id=1, title="Two Sum", category="arrays", wizzy_scope="in")]})
        self.json(self.suite / "problems/manifest.json", {"problems": [dict(id=1, file=self.source.name, present=True)]})
        self.previous = {"schema": 2, "governingClauses": {"G056": "unchanged"}, "selectedEntries": [{
            "id": 1, "source": qualify.binding(self.source), "drivers": self.drivers,
            "readability": {lang: {"score": 4, "locality": "Explicit two-position witness", "context": "two sum"}
                            for lang in self.drivers},
            "size": {lang: {"solver_source_lines": 3} for lang in self.drivers},
            "originalDomain": "two positions", "cost": {"time": "O(n)", "storage": "O(n)"},
            "diagnostics": {"authoringFriction": [{"problem": 1, "observation": "historical"}]},
        }]}
        self.previous_path = self.json(self.root / "previous.json", self.previous)
        self.reviews_path = self.json(self.root / "review-new-date.json", {"reviews": []})
        self.authoring_path = self.json(self.root / "authoring.json", {"friction": [], "uncoveredObligations": []})
        self.catalogue = self.make_catalogue()
        self.catalogue_path = self.json(self.root / "catalogue.json", self.catalogue)
        self.assessment = compare_arrays.assess(self.chosen, "R 0 1\n")
        self.entry = self.make_entry()
        inputs = qualify.execution_inputs("arrays")
        wzi = {"source_binding": "built-from-recorded-inputs", "build": process(),
               "binary": {"sha256": "historical-binary"}, "compiler_inputs": self.old_identity}
        self.wzi_path = self.json(self.root / "wzi.json", wzi)
        builds = {"family": "arrays", "complete": True, "source_bindings": self.bindings,
                  "compiler_inputs": self.old_identity, "input_bindings": inputs}
        self.build_path = self.json(self.root / "build.json", builds)
        self.receipt = dict(tag="WZAUDIT", schema=compare_arrays.RUN_SCHEMA, family="arrays", complete=True,
                            source_stable=True, tools_stable=True,
                            compiler_inputs_stable=True, binaries_stable=True, materialized_inputs_stable=True,
                            source_bindings=self.bindings, input_bindings=inputs,
                            build_receipt=qualify.binding(self.build_path), wzi_receipt=qualify.binding(self.wzi_path),
                            runs=2, warmups=1, stamp="2025-01-02-old-measurement", records=[self.entry])
        self.run_path = self.json(self.root / "run.json", self.receipt)

    def write(self, path, text):
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8", newline="\n")
        return path

    def json(self, path, value):
        return self.write(path, json.dumps(value))

    def retained_process(self, name, stdout="R 0 1\n", stderr=""):
        value = process()
        del value["stdout"], value["stderr"]
        for stream, text in (("stdout", stdout), ("stderr", stderr)):
            value[stream + "_artifact"] = qualify.binding(self.write(self.root / (name + "." + stream), text))
        return value

    def observer_output(self, backend):
        counters = "allocations system_allocations reuses retains releases logical_frees system_frees cow_clones byte_slices byte_slice_retained bytes_copied crossing_moves crossing_copies crossing_promotes immortal_allocations immortal_hits live peak_live pooled peak_pooled deferred peak_deferred deferred_enqueued deferred_drained deferred_turns max_deferred_batch unbudgeted_drained".split()
        transitions = "call_exits spawn_exits vm_fallbacks region_starts closure_starts exports yields tree_copies tree_copied_fields tree_arena_resets tree_reclaimed_fields".split()
        return "\n".join(json.dumps(dict(tag="WZAUDIT", schema=1, backend=backend, phase=phase,
            boundary="guest wrapper plus guest teardown; includes file reading, parsing, input construction, solver, output formatting; compiler and VM construction excluded",
            success=True, failure=None, stdout="R 0 1\n", stderr="", counters=dict.fromkeys(counters, 0),
            transitions=dict.fromkeys(transitions, 0), body_admission=[dict(body=0, name="two_sum", complete_native_support=None if backend == "vm" else False)]))
            for phase in ("fresh-process", "after-one-prior-wrapper"))

    def make_entry(self):
        entry = dict(problem=1, outcome="pass-original-and-explicit-extensions",
                     input=qualify.binding(self.write(self.root / "inputs.txt", "9 2 7\n")),
                     correctness=[], samples=[], allocations=[], process_seconds={})
        for language in qualify.ROUTES:
            entry["correctness"].append(dict(language=language, assessment=self.assessment, error=None,
                                             process=self.retained_process(language + "-correctness")))
        for language in ("wizzy", "python", "go", "rust"):
            for i in range(3):
                entry["samples"].append(dict(language=language, iteration=i, warmup=i == 0,
                    error=None, assessment=self.assessment, process=self.retained_process(f"{language}-{i}")))
            entry["process_seconds"][language] = {"samples": [0.01, 0.01], "median": 0.01}
        for language, fields in {
            "python": ["current_tracked_bytes", "peak_tracked_bytes"],
            "go": ["mallocs", "frees", "total_alloc_bytes", "heap_alloc_before", "heap_alloc_after"],
            "rust": ["allocations", "deallocations", "reallocations", "requested_bytes", "freed_bytes"],
        }.items():
            metrics = dict(case=0, boundary="after input construction", **dict.fromkeys(fields, 0))
            entry["allocations"].append(dict(language=language, error=None, metrics=[metrics],
                process=self.retained_process(language + "-allocation", stderr=json.dumps(metrics))))
        for backend in ("vm", "native"):
            output = self.observer_output(backend)
            metrics = compare_arrays.wizzy_allocation_rows(output, self.chosen, backend)
            entry["allocations"].append(dict(language="wizzy-" + backend, error=None, metrics=metrics,
                process=self.retained_process(backend + "-allocation", stdout=output)))
        return entry

    def make_catalogue(self):
        tests = json.dumps([dict(test="two positions", passed=True, output="", report=None)])
        return dict(tag="WZAUDIT", schema=3, complete=True, binary_stable=True, compiler_inputs_stable=True, timeout=120,
            stamp="2026-10-23-new-candidate", provenance=dict(source_binding="built-from-recorded-inputs",
                build=process(), compiler_inputs=self.identity),
            harness={"files": [{"file": path.relative_to(self.root).as_posix(), "sha256": evidence.sha256(path)}
                               for path in (self.suite / "harness").glob("*.py")]},
            selection=["problems/" + self.source.name], records=[dict(file=self.source.name, dir="problems",
                source_stable=True, source_sha256=evidence.sha256(self.source), outcome="pass",
                expectation={"kind": "tests-pass", "fmt": "canonical"},
                steps=dict(fmt=process(), check=process("[]"), test_vm=process(tests)))])

    def build(self):
        return qualify.build([("arrays", self.run_path)], self.previous_path, self.reviews_path,
                             self.authoring_path, self.catalogue_path)

    def test_full_refresh_preserves_historical_compiler_and_schema2_evidence(self):
        result = self.build()
        self.assertEqual(result["date"], "2026-10-23")
        self.assertEqual(result["counts"]["currentVerification"], {"pass": 1})
        run = result["inputs"]["comparisonRuns"][0]
        self.assertEqual(run["measured_at"], "2025-01-02-old-measurement")
        self.assertEqual(run["compiler"]["differs_from_this_tree"], ["crates/compiler.rs"])
        self.assertEqual(result["catalogueCompiler"]["differs_from_this_tree"], [])
        entry = result["selectedEntries"][0]
        self.assertEqual(entry["diagnostics"]["authoringFriction"], [{"problem": 1, "observation": "historical"}])
        self.assertEqual(entry["readability"]["wzi"]["record"], qualify.binding(self.previous_path))

    def command(self, output):
        return ["--run", f"arrays={self.run_path}", "--previous", str(self.previous_path),
                "--reviews", str(self.reviews_path), "--authoring", str(self.authoring_path),
                "--catalogue", str(self.catalogue_path), "--output", str(output)]

    def test_output_is_written_only_to_a_distinct_destination(self):
        output = self.root / "qualification.json"
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(qualify.main(self.command(output)), 0)
        self.assertEqual(qualify.load(output)["counts"]["qualified"], 1)

    def test_output_cannot_overwrite_top_level_or_nested_evidence(self):
        paths = [self.previous_path, self.reviews_path, self.authoring_path,
                 self.catalogue_path, self.run_path, self.build_path, self.wzi_path,
                 self.root / self.entry["input"]["path"]]
        for phase in ("correctness", "samples", "allocations"):
            paths.extend(self.root / item["process"][stream + "_artifact"]["path"]
                         for item in self.entry[phase] for stream in ("stdout", "stderr"))
        alias = self.root / "stdout-hardlink.json"
        alias.hardlink_to(paths[-2])
        paths.extend((alias, self.root / "evals/../inputs.txt"))
        for path in paths:
            before = path.read_bytes()
            stderr = io.StringIO()
            with self.subTest(path=path.name), contextlib.redirect_stderr(stderr):
                with self.assertRaises(SystemExit) as caught:
                    qualify.main(self.command(path))
                self.assertEqual(caught.exception.code, 2)
                self.assertIn("output must not overwrite an evidence input", stderr.getvalue())
                self.assertEqual(path.read_bytes(), before)

    def test_output_cannot_overwrite_bound_sources_or_data(self):
        paths = [self.source, self.suite / "problems/manifest.json", self.suite / "problems/catalog.json",
                 self.family / "contract.json", self.suite / "results/manifest-baseline-baseline.json",
                 self.suite / "results/prior-review.json", self.suite / "harness/run_suite.py",
                 self.root / "crates/compiler.rs"]
        paths.extend(self.root / driver["path"] for driver in self.drivers.values())
        paths.extend(self.root / name for name in qualify.execution_inputs("arrays"))
        for path in paths:
            before = path.read_bytes()
            stderr = io.StringIO()
            with self.subTest(path=path.name), contextlib.redirect_stderr(stderr):
                with self.assertRaises(SystemExit) as caught:
                    qualify.main(self.command(path))
                self.assertEqual(caught.exception.code, 2)
                self.assertIn("output must not overwrite an evidence input", stderr.getvalue())
                self.assertEqual(path.read_bytes(), before)

    def test_changed_driver_cannot_inherit_comparison_credit(self):
        driver = self.root / self.drivers["py"]["path"]
        self.write(driver, driver.read_text() + "# changed\n")
        with self.assertRaisesRegex(ValueError, "driver bindings"):
            self.build()

    def test_oracle_and_population_changes_refuse_old_measurements(self):
        for path in (self.family / "cases.json", self.suite / "harness/array_oracles.py"):
            before = path.read_bytes()
            self.write(path, "changed")
            with self.subTest(path=path.name), self.assertRaisesRegex(ValueError, "oracle or population"):
                self.build()
            path.write_bytes(before)

    def test_missing_changed_and_wrong_output_are_not_evidence(self):
        artifact = self.root / self.entry["correctness"][0]["process"]["stdout_artifact"]["path"]
        before = artifact.read_bytes()
        artifact.unlink()
        with self.assertRaisesRegex(ValueError, "retained artifact"):
            self.build()
        self.write(artifact, "R 0 0\n")
        with self.assertRaisesRegex(ValueError, "retained artifact"):
            self.build()
        self.receipt["records"][0]["correctness"][0]["process"]["stdout_artifact"] = qualify.binding(artifact)
        self.json(self.run_path, self.receipt)
        with self.assertRaisesRegex(ValueError, "two positions"):
            self.build()
        artifact.write_bytes(before)

    def test_a_run_from_before_the_vm_only_routes_is_refused_by_its_schema(self):
        self.receipt["schema"] = 1
        self.receipt["records"][0]["correctness"].append(dict(self.entry["correctness"][0], language="wizzy-tree"))
        self.json(self.run_path, self.receipt)
        with self.assertRaisesRegex(ValueError, "run receipt schema 1 is not 2; an older run also checked the tree walker"):
            self.build()

    def test_missing_mismatched_or_changed_build_receipt_is_refused(self):
        self.write(self.build_path, "{}")
        with self.assertRaisesRegex(ValueError, "retained artifact"):
            self.build()
        self.receipt["build_receipt"] = qualify.binding(self.build_path)
        self.json(self.run_path, self.receipt)
        with self.assertRaisesRegex(ValueError, "build provenance"):
            self.build()

    def test_catalogue_rejects_partial_stale_unattested_and_looser_budget(self):
        for mutate in (
            lambda x: x.update(complete=False), lambda x: x.update(timeout=600),
            lambda x: x["selection"].clear(), lambda x: x["records"].clear(),
            lambda x: x["provenance"].update(source_binding="unattested"),
            lambda x: x["provenance"].update(compiler_inputs=self.old_identity),
            lambda x: x["records"][0].update(source_sha256="old"),
            lambda x: x["records"][0]["steps"]["test_vm"].update(stdout="[]"),
        ):
            candidate = copy.deepcopy(self.catalogue)
            mutate(candidate)
            self.json(self.catalogue_path, candidate)
            with self.subTest(candidate=candidate), self.assertRaises(ValueError):
                self.build()

    def test_catalogue_failure_stays_a_failure(self):
        self.catalogue["records"][0]["outcome"] = "timeout"
        self.json(self.catalogue_path, self.catalogue)
        result = self.build()
        self.assertEqual(result["all150Dispositions"][0]["currentVerification"], "timeout")

    def test_premium_exclusion_leaves_the_local_outcome_to_the_catalogue(self):
        codec = self.write(self.suite / "problems/lc0271_encode_and_decode_strings.wzi", "fn main() {}\n")
        self.json(self.suite / "problems/catalog.json", {"problems": [
            dict(id=1, title="Two Sum", category="arrays", wizzy_scope="in"),
            dict(id=271, title="Encode and Decode Strings", category="strings", wizzy_scope="in")]})
        self.json(self.suite / "problems/manifest.json", {"problems": [
            dict(id=1, file=self.source.name, present=True), dict(id=271, file=codec.name, present=True)]})
        inputs = qualify.execution_inputs("arrays")
        builds = dict(json.loads(self.build_path.read_text()), input_bindings=inputs)
        self.json(self.build_path, builds)
        self.json(self.run_path, dict(self.receipt, input_bindings=inputs, build_receipt=qualify.binding(self.build_path)))
        self.catalogue["selection"].append("problems/" + codec.name)
        self.catalogue["records"].append(dict(self.catalogue["records"][0], file=codec.name,
                                              source_sha256=evidence.sha256(codec)))
        for outcome in ("pass", "timeout"):
            self.catalogue["records"][1]["outcome"] = outcome
            self.json(self.catalogue_path, self.catalogue)
            with self.subTest(outcome=outcome):
                result = self.build()
                codec_row = result["all150Dispositions"][1]
                self.assertEqual(codec_row["currentVerification"], outcome)
                self.assertFalse(codec_row["qualified"])
                self.assertEqual(codec_row["reason"], "The primary statement is premium-only and unverified, "
                                                      "so no original contract can be bound")
                self.assertEqual(result["counts"]["qualified"], 1)

    def test_review_requires_each_current_concrete_source_and_reports_its_filename(self):
        review = dict(id=1, file="problems/" + self.source.name, source_sha256=self.row["source_sha256"],
                      verdict="accept", drivers=self.drivers,
                      readability=self.previous["selectedEntries"][0]["readability"])
        self.json(self.reviews_path, {"reviews": [review]})
        self.assertEqual(self.build()["selectedEntries"][0]["readability"]["wzi"]["source"], self.reviews_path.name)
        for field, value in (("source_sha256", "stale"), ("drivers", {}), ("verdict", "reject")):
            candidate = dict(review, **{field: value})
            self.json(self.reviews_path, {"reviews": [candidate]})
            with self.subTest(field=field), self.assertRaisesRegex(ValueError, "current four sources"):
                self.build()

    def test_previous_score_cannot_cross_a_changed_driver(self):
        previous = copy.deepcopy(self.previous)
        previous["selectedEntries"][0]["drivers"]["wzi"]["sha256"] = "old"
        self.json(self.previous_path, previous)
        with self.assertRaisesRegex(ValueError, "readability judgment"):
            self.build()

    def test_legacy_readability_requires_its_recorded_driver_hash(self):
        legacy = {"schema": 1, "selectedEntries": [{"id": 1, "sizeReadabilityFourConcreteSources": [
            dict(language=lang, **driver, size={"solver_source_lines": 3},
                 readability={"score": 4, "localityControlNaming": "Simple", "requiredContext": "None"})
            for lang, driver in self.drivers.items()]}]}
        self.assertEqual(set(qualify.old_readability(legacy, 1, self.drivers)), set(self.drivers))
        legacy["selectedEntries"][0]["sizeReadabilityFourConcreteSources"][0]["sha256"] = "old"
        self.assertNotIn("wzi", qualify.old_readability(legacy, 1, self.drivers))

    def test_duplicate_family_and_duplicate_routes_are_refused(self):
        with self.assertRaisesRegex(ValueError, "exactly one"):
            qualify.build([("arrays", self.run_path)] * 2, self.previous_path, self.reviews_path,
                          self.authoring_path, self.catalogue_path)
        self.receipt["records"][0]["correctness"].append(self.entry["correctness"][0])
        self.json(self.run_path, self.receipt)
        with self.assertRaisesRegex(ValueError, "duplicate correctness"):
            self.build()

    def test_population_sample_and_allocation_boundaries_are_checked(self):
        for mutate in (
            lambda x: x["samples"].pop(),
            lambda x: x["samples"][0].update(warmup=False),
            lambda x: x["process_seconds"]["wizzy"].update(median=9),
            lambda x: x["allocations"].pop(),
            lambda x: x["allocations"][0]["metrics"][0].update(peak_tracked_bytes=99),
        ):
            candidate = copy.deepcopy(self.entry)
            mutate(candidate)
            with self.subTest(candidate=candidate), self.assertRaises(ValueError):
                qualify.comparison_entry(candidate, self.chosen, self.receipt, "arrays")
        self.write(self.root / "inputs.txt", "9 2 2\n")
        changed = copy.deepcopy(self.entry)
        changed["input"] = qualify.binding(self.root / "inputs.txt")
        with self.assertRaisesRegex(ValueError, "input population"):
            qualify.comparison_entry(changed, self.chosen, self.receipt, "arrays")

    def test_bounded_native_refusal_stays_distinct_from_completed_measurement(self):
        candidate = copy.deepcopy(self.entry)
        native = candidate["allocations"].pop()
        native["process"]["exit"] = 1
        candidate["native_diagnostic"] = dict(input=candidate["input"], process=native["process"],
                                              outcome="refused", error="unsupported body", metrics=None)
        qualify.comparison_entry(candidate, self.chosen, self.receipt, "fixture")
        candidate["native_diagnostic"].update(outcome="complete", error=None, metrics=native["metrics"])
        with self.assertRaisesRegex(ValueError, "process did not succeed"):
            qualify.comparison_entry(candidate, self.chosen, self.receipt, "fixture")


if __name__ == "__main__":
    unittest.main()
