"""WZAUDIT: semantic validators and strict comparison protocol boundaries."""

import unittest
import copy
import json
import importlib.util
import io
from pathlib import Path
import tempfile
from unittest.mock import patch

import array_oracles as oracle
import compare_arrays as comparison
from retained import needs_retained


class ArrayOracles(unittest.TestCase):
    def test_pairs_accept_either_order_but_refuse_self_reuse(self):
        oracle.validate_output(1, [3, 3], 6, [1, 0])
        with self.assertRaises(ValueError):
            oracle.validate_output(1, [3, 3], 6, [0, 0])
        with self.assertRaises(ValueError):
            oracle.validate_output(1, [3, 3], 6, None)
        oracle.validate_output(1, [3], 6, None, original=False)

    def test_sorted_pair_requires_ascending_one_based_indices(self):
        oracle.validate_output(167, [2, 7, 11, 15], 9, [1, 2])
        with self.assertRaisesRegex(ValueError, "ascending"):
            oracle.validate_output(167, [2, 7, 11, 15], 9, [2, 1])
        oracle.validate_output(1, [2, 7, 11, 15], 9, [1, 0])

    def test_extensions_keep_unused_parameters_order_and_representation_bounds(self):
        for problem, numbers, parameter in ((217, [1], 5), (167, [3, 1], 4),
                                            (1, [10**9 + 1], 0), (347, [], 2**63)):
            with self.assertRaises(ValueError):
                oracle.validate_input(problem, numbers, parameter, original=False)

    @needs_retained
    def test_cases_reject_missing_domains_and_unknown_schema_fields(self):
        document = json.loads((comparison.ARRAYS / "cases.json").read_text(encoding="utf-8"))
        for change in (lambda x: x.update(schema=True),
                       lambda x: x.update(ignored=True),
                       lambda x: x["small_domains"].pop(),
                       lambda x: x["small_domains"].append(x["small_domains"][0])):
            bad = copy.deepcopy(document)
            change(bad)
            with self.assertRaises(ValueError):
                oracle.cases(bad)

    def test_full_pair_uniqueness_is_independent_of_selected_indices(self):
        oracle.validate_input(1, [-10**9, *range(1, 9999), 10**9], 0)
        with self.assertRaises(ValueError):
            oracle.validate_input(1, [1, 2, 3, 4], 5)

    def test_scalar_wrong_answer_twins(self):
        for problem, numbers, good in [(11, [1, 8, 6, 2, 5, 4, 8, 3, 7], 49),
                                       (128, [100, 4, 200, 1, 3, 2], 4),
                                       (217, [1, 2, 1], 1)]:
            oracle.validate_output(problem, numbers, 0, [good])
            with self.assertRaises(ValueError):
                oracle.validate_output(problem, numbers, 0, [good + 1])

    def test_triplet_multiplicity_fullness_and_duplicate_sensitivity(self):
        oracle.validate_output(15, [-1, 0, 1, 2, -1, -4], 0, [-1, -1, 2, -1, 0, 1])
        for bad in [[-1, 0, 1], [-1, -1, 2, -1, 0, 1, -1, 0, 1], [-1, -1, 2, -1]]:
            with self.assertRaises(ValueError):
                oracle.validate_output(15, [-1, 0, 1, 2, -1, -4], 0, bad)

    def test_exact_products_and_signed32_original_contract(self):
        oracle.validate_output(238, [-30, 0, 30], 0, [0, -900, 0])
        oracle.validate_input(238, [30] * 6 + [2, -1], 0)
        with self.assertRaises(ValueError):
            oracle.validate_input(238, [30] * 7, 0)
        with self.assertRaises(ValueError):
            oracle.validate_output(238, [1, 2, 3, 4], 0, [24, 12, 8, 5])

    def test_top_k_original_order_and_extension_are_separate(self):
        oracle.validate_output(347, [1, 1, 1, 2, 2, 3], 2, [2, 1])
        with self.assertRaises(ValueError):
            oracle.validate_output(347, [1, 1, 1, 2, 2, 3], 2, [1, 1])
        with self.assertRaises(ValueError):
            oracle.validate_input(347, [7, 9, 7, 9], 1)
        oracle.validate_output(347, [7, 9, 7, 9], 1, [7], original=False)
        with self.assertRaises(ValueError):
            oracle.validate_output(347, [7, 9, 7, 9], 1, [9], original=False)

    def test_unknown_recipe_fields_are_rejected(self):
        self.assertEqual(oracle.materialize({"kind": "range", "start": 0, "stop": 3, "step": 1}), [0, 1, 2])
        with self.assertRaises(ValueError):
            oracle.materialize({"kind": "literal", "values": [], "ignored": True})
        with self.assertRaises(ValueError):
            oracle.materialize({"kind": "future"})

    @needs_retained
    def test_inventory_preserves_every_original_maximum(self):
        contract, selected = comparison.inventory()
        self.assertEqual(contract["denominator"], 150)
        self.assertEqual(set(oracle.IDS), {x["problem"] for x in selected})
        for problem, bounds in oracle.BOUNDS.items():
            self.assertTrue(any(x["problem"] == problem and len(x["numbers"]) == bounds[1]
                                and x["domain"] == "original" for x in selected))

    @needs_retained
    def test_top_k_covers_absolute_distinct_and_result_maximum(self):
        _, selected = comparison.inventory()
        maximum = next(x for x in selected if x["name"] == "top-k-full-absolute-cardinality")
        self.assertEqual(maximum["domain"], "original")
        self.assertEqual(len(maximum["numbers"]), 100_000)
        self.assertEqual(maximum["parameter"], 20_001)
        self.assertEqual(set(maximum["numbers"]), set(range(-10_000, 10_001)))


class OutputBoundary(unittest.TestCase):
    def test_structured_median_wire_refuses_inexact_actual_float(self):
        path = comparison.STRUCTURED / "lc0295_find_median_from_data_stream" / "main.py"
        spec = importlib.util.spec_from_file_location("structured_median_driver", path)
        driver = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(driver)
        with tempfile.TemporaryDirectory() as directory:
            cases = Path(directory) / "cases.txt"
            cases.write_text("0 3 0 0 0 1 1\n", encoding="utf-8")
            for value in (0.6, float("inf"), float("nan")):
                with patch.object(driver.sys, "argv", [str(path), str(cases)]), patch.object(driver, "run_stream", return_value=[None, None, value]), patch("sys.stdout", new_callable=io.StringIO) as output:
                    with self.assertRaises(AssertionError):
                        driver.main()
                    self.assertEqual(output.getvalue(), "")
            with patch.object(driver.sys, "argv", [str(path), str(cases)]), patch("sys.stdout", new_callable=io.StringIO) as output:
                driver.main()
                self.assertEqual(output.getvalue(), "R 3 0 0 1 1\n")

    def test_matrix_family_preserves_array_order_and_complete_outputs(self):
        comparison.family_oracle("matrix-numeric-algorithms")
        selected = [{"name": "ascending-one-based", "problem": 167, "numbers": [2, 7, 11, 15],
                     "parameter": 9, "domain": "original", "analytic": None}]
        self.assertEqual(comparison.assess(selected, "R 1 2\n")["rows"], 1)
        with self.assertRaises(ValueError):
            comparison.assess(selected, "R 2 1\n")
        with self.assertRaises(ValueError):
            comparison.assess(selected, "R 1 2\nR 1 2\n")

    def test_text_family_addition_preserves_two_sum_ii_order_relation(self):
        comparison.family_oracle("text-algorithms")
        selected = [{"name": "ascending-one-based", "problem": 167, "numbers": [2, 7, 11, 15],
                     "parameter": 9, "domain": "original", "analytic": None}]
        self.assertEqual(comparison.assess(selected, "R 1 2\n")["rows"], 1)
        with self.assertRaises(ValueError):
            comparison.assess(selected, "R 2 1\n")

    def test_complete_and_empty_results(self):
        self.assertEqual(comparison.parse_output("R 0 1\nR\nR none\n", 3), [[0, 1], [], None])

    def test_missing_extra_malformed_and_noncanonical_results(self):
        for text in ["", "R 1\nR 2\n", "result 1\n", "R true\n", "R 01\n", "R  1\n"]:
            with self.assertRaises(ValueError):
                comparison.parse_output(text, 1)

    def test_boolean_is_not_an_integer_input_or_output(self):
        with self.assertRaises(ValueError):
            oracle.validate_input(217, [True], 0)
        with self.assertRaises(ValueError):
            oracle.validate_output(217, [1], 0, [False])

    def test_allocation_rows_reject_wrong_shape_population_and_counts(self):
        good = {"case": 0, "current_tracked_bytes": 5, "peak_tracked_bytes": 9,
                "boundary": "solver after input construction"}
        self.assertEqual(comparison.allocation_rows("python", json.dumps(good), 1), [good])
        for bad in ([], dict(good, ignored=0), dict(good, case=1),
                    dict(good, peak_tracked_bytes=4), dict(good, current_tracked_bytes=True),
                    dict(good, boundary="unattributed")):
            with self.assertRaises(ValueError):
                comparison.allocation_rows("python", json.dumps(bad), 1)
        with self.assertRaises(ValueError):
            comparison.allocation_rows("python", "", 1)

    def test_failed_process_artifacts_preserve_partial_output(self):
        result = {"stdout": "R 1\n", "stderr": "partial failure", "exit": None,
                  "timeout": True, "error": None, "panic": False, "seconds": 1.0}
        with tempfile.TemporaryDirectory() as directory:
            retained = comparison.retain_process(result, Path(directory), "failure")
            self.assertTrue(retained["timeout"])
            for stream in ("stdout", "stderr"):
                artifact = retained[stream + "_artifact"]
                self.assertEqual(Path(artifact["path"]).read_text(), result[stream])
                self.assertEqual(comparison.sha256(artifact["path"]), artifact["sha256"])
            with self.assertRaises(ValueError):
                comparison.retain_process(result, Path(directory), "failure")

    def test_unknown_and_inert_operation_flags_are_refused(self):
        for args in (["--inventory", "--future"], ["--inventory", "--runs", "3"],
                     ["--build-drivers", "--output", "unused.json", "--warmups", "0"]):
            with self.assertRaises(SystemExit) as error, patch("sys.stderr"):
                comparison.main(args)
            self.assertEqual(error.exception.code, 2)

    def test_nonfinite_timeout_is_refused_before_build_or_execution(self):
        operations = [("--build-drivers", "build_drivers", []),
                      ("--run", "measure", ["--build-receipt", "unused", "--wzi-receipt", "unused"])]
        for operation, target, paths in operations:
            for value in ("nan", "inf", "-inf", "1e309"):
                with patch.object(comparison, target) as invoked, patch("sys.stderr"):
                    with self.assertRaises(SystemExit) as error:
                        comparison.main([operation, "--output", "unused", "--timeout=" + value, *paths])
                    self.assertEqual(error.exception.code, 2)
                    invoked.assert_not_called()
            with patch.object(comparison, target) as invoked:
                self.assertEqual(comparison.main([operation, "--output", "unused", "--timeout=1800", *paths]), 0)
                self.assertEqual(invoked.call_args.args[1 if target == "build_drivers" else -1], 1800)

    def test_structured_family_requires_one_warmup_before_dispatch(self):
        args = ["--family", "structured-algorithms", "--run", "--output", "unused.json",
                "--build-receipt", "unused-builds", "--wzi-receipt", "unused-wzi", "--runs", "3"]
        for warmups in ("0", "2"):
            with patch.object(comparison, "measure") as invoked, patch("sys.stderr"):
                with self.assertRaises(SystemExit) as error:
                    comparison.main([*args, "--warmups", warmups])
                self.assertEqual(error.exception.code, 2)
                invoked.assert_not_called()
        with patch.object(comparison, "measure") as invoked:
            self.assertEqual(comparison.main([*args, "--warmups", "1"]), 0)
            self.assertEqual(invoked.call_args.args[3:5], (3, 1))

    def wizzy_observer_rows(self):
        counters = dict.fromkeys(("allocations", "system_allocations", "reuses", "retains", "releases", "logical_frees",
                                  "system_frees", "cow_clones", "byte_slices", "byte_slice_retained", "bytes_copied",
                                  "crossing_moves", "crossing_copies", "crossing_promotes", "immortal_allocations", "immortal_hits", "live", "peak_live",
                                  "pooled", "peak_pooled", "deferred", "peak_deferred", "deferred_enqueued", "deferred_drained",
                                  "deferred_turns", "max_deferred_batch", "unbudgeted_drained"), 0)
        transitions = dict.fromkeys(("call_exits", "spawn_exits", "vm_fallbacks", "region_starts", "closure_starts", "exports",
                                     "yields", "tree_copies", "tree_copied_fields", "tree_arena_resets", "tree_reclaimed_fields"), 0)
        return [{"tag": "WZAUDIT", "schema": 1, "backend": "vm", "phase": phase,
                 "boundary": ("guest wrapper plus guest teardown; includes file reading, parsing, input construction, "
                              "solver, output formatting; compiler and VM construction excluded"), "success": True, "failure": None,
                 "stdout": "", "stderr": "", "counters": counters, "transitions": transitions,
                 "body_admission": [{"body": 0, "name": "main", "complete_native_support": None}]}
                for phase in ("fresh-process", "after-one-prior-wrapper")]

    def test_wizzy_observer_requires_integer_schema_version(self):
        rows = self.wizzy_observer_rows()
        encode = lambda values: "\n".join(json.dumps(row) for row in values)
        self.assertEqual(len(comparison.wizzy_allocation_rows(encode(rows), [], "vm")), 2)
        for version in (True, 1.0):
            malformed = copy.deepcopy(rows)
            malformed[0]["schema"] = version
            with self.assertRaisesRegex(ValueError, "wrong Wizzy observer identity"):
                comparison.wizzy_allocation_rows(encode(malformed), [], "vm")

    def test_wizzy_observer_requires_empty_text_stderr_and_actual_boundary(self):
        rows = self.wizzy_observer_rows()
        producer = Path(comparison.ARRAYS) / "observer/src/main.rs"
        self.assertIn(json.dumps(rows[0]["boundary"]), producer.read_text(encoding="utf-8"))
        encode = lambda values: "\n".join(json.dumps(row) for row in values)
        self.assertEqual(len(comparison.wizzy_allocation_rows(encode(rows), [], "vm")), 2)
        for stderr in (None, False, 0, [], {}, "guest error"):
            malformed = copy.deepcopy(rows)
            malformed[0]["stderr"] = stderr
            with self.subTest(stderr=stderr), self.assertRaisesRegex(ValueError, "failed guest outcome"):
                comparison.wizzy_allocation_rows(encode(malformed), [], "vm")
        for boundary in (None, False, 0, [], "input construction", "solver only after input construction", "" ):
            malformed = copy.deepcopy(rows)
            malformed[0]["boundary"] = boundary
            with self.subTest(boundary=boundary), self.assertRaisesRegex(ValueError, "wrapper boundary absent"):
                comparison.wizzy_allocation_rows(encode(malformed), [], "vm")

    def test_build_receipt_rejects_missing_wrong_changed_and_unknown_rows(self):
        names = [f"{n}-{language}" for n in oracle.IDS for language in ("go", "rust-timing", "rust-observe")]
        names.append("wizzy-observe")
        good = [{"name": name, "process": {"exit": 0, "timeout": False, "error": None, "panic": False},
                 "sources": {"source": "bound"}, "profile": "optimized", "binary": "binary",
                 "binary_sha256": "bound", "source_stable": True, "pass": True} for name in names]
        with patch.object(comparison, "sha256", return_value="bound"):
            comparison.validate_build_rows(good)
            for change in (lambda x: x.pop(), lambda x: x[0].update(name=x[1]["name"]),
                           lambda x: x[0].update(ignored=0), lambda x: x[0].update(binary_sha256="changed"),
                           lambda x: x[0].update(sources={"source": "changed"}),
                           lambda x: x[0].update(**{"pass": False})):
                bad = copy.deepcopy(good)
                change(bad)
                with self.assertRaises(ValueError):
                    comparison.validate_build_rows(bad)


class ManifestLifecycle(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.suite = Path(self.temporary.name)
        (self.suite / "problems").mkdir()
        (self.suite / "results").mkdir()
        self.catalog = [{"id": number, "slug": f"problem-{number}"} for number in range(1, 151)]
        self.catalog_path = self.suite / "problems" / "catalog.json"
        self.catalog_path.write_text(json.dumps({"problems": self.catalog}), encoding="utf-8")
        self.recovery = self.suite / "results" / "recovery-2026-09-05.json"
        self.recovery.write_text(json.dumps({"tag": "WZAUDIT", "authoring": []}), encoding="utf-8")
        self.live = {"tag": "WZAUDIT", "schemaVersion": 2,
                     "catalog_sha256": comparison.sha256(self.catalog_path),
                     "recovery_sha256": comparison.sha256(self.recovery),
                     "problems": [{"id": row["id"], "file": f"lc{row['id']:04d}_problem_{row['id']}.wzi",
                                   "catalog": row, "present": False, "source_sha256": None,
                                   "verification": {"status": "pass", "observations": []},
                                   "implementation_review": {"status": "current-source-reviewed"}}
                                  for row in self.catalog]}
        self.live_path = self.suite / "problems" / "manifest.json"
        self.save()
        self.patcher = patch.object(comparison, "SUITE", self.suite)
        self.patcher.start()

    def tearDown(self):
        self.patcher.stop()
        self.temporary.cleanup()

    def save(self):
        self.live_path.write_text(json.dumps(self.live), encoding="utf-8")

    def test_exact_archive_is_mandatory_and_cannot_fall_back_to_live(self):
        digest = comparison.sha256(self.live_path)
        contract = {"original_manifest_sha256": digest}
        with self.assertRaisesRegex(ValueError, "archive"):
            comparison.historical_manifest(contract)
        archive = self.suite / "results" / ("manifest-baseline-" + digest + ".json")
        archive.write_bytes(self.live_path.read_bytes())
        self.assertEqual(comparison.historical_manifest(contract), self.live)
        archive.write_bytes(archive.read_bytes() + b" ")
        with self.assertRaisesRegex(ValueError, "archive"):
            comparison.historical_manifest(contract)

    def test_live_identity_is_independent_of_serialized_freshness(self):
        self.assertEqual(len(comparison.current_manifest()[0]["problems"]), 150)
        original = copy.deepcopy(self.live)
        for change in (lambda x: x["problems"].pop(),
                       lambda x: x["problems"].append(x["problems"][0]),
                       lambda x: x["problems"][0].update(id=True),
                       lambda x: x["problems"][0].update(file="../outside.wzi"),
                       lambda x: x["problems"][0].update(present=0),
                       lambda x: x["problems"][0]["catalog"].update(slug="changed")):
            self.live = copy.deepcopy(original)
            change(self.live)
            self.save()
            with self.assertRaises(ValueError):
                comparison.current_manifest()

    def test_added_or_changed_source_requires_current_identity(self):
        row = self.live["problems"][0]
        source = self.suite / "problems" / row["file"]
        source.write_text("fn main() {}", encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "source identity"):
            comparison.current_manifest()
        row.update(present=True, source_sha256=comparison.sha256(source))
        self.save()
        comparison.current_manifest()
        source.write_text("fn main() { let value = 1 }", encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "source identity"):
            comparison.current_manifest()

    def test_current_file_spelling_retains_canonical_historical_names(self):
        row = self.live["problems"][14]
        row["file"] = "lc0015_three_sum.wzi"
        source = self.suite / "problems" / row["file"]
        source.write_text("fn main() {}", encoding="utf-8")
        row.update(present=True, source_sha256=comparison.sha256(source))
        self.save()
        self.assertEqual(comparison.current_manifest()[0]["problems"][14]["file"], source.name)

    def test_input_binding_creation_detects_review_and_previously_missing_run(self):
        directory = self.suite / "comparisons" / "arrays"
        directory.mkdir(parents=True)
        (directory / "contract.json").write_text(json.dumps({"original_manifest_sha256": comparison.sha256(self.live_path)}), encoding="utf-8")
        self.live["problems"][0]["verification"]["observations"] = [{"run": "results/missing-run.json"}]
        self.save()
        import build_manifest
        with patch.object(comparison, "family_directory", return_value=directory), patch.object(comparison, "REPO", self.suite), patch.object(comparison, "ARRAYS", directory), patch.object(build_manifest, "SUITE", self.suite):
            for name in ("review-batch99-2026-10-11.json", "missing-run.json"):
                before = comparison.input_bindings()
                path = self.suite / "results" / name
                path.write_text(json.dumps({"tag": "WZAUDIT", "schema": 1, "reviewer": "synthetic implementation fixture", "reviews": []}) if name.startswith("review-") else "{}", encoding="utf-8")
                after = comparison.input_bindings()
                self.assertNotEqual(before, after)
                added = {key: digest for key, digest in after.items() if key not in before}
                self.assertEqual(list(added.values()), [comparison.sha256(path)])

    def test_scope_context_creation_and_mutation_change_input_identity(self):
        directory = self.suite / "comparisons" / "arrays"
        directory.mkdir(parents=True)
        (directory / "contract.json").write_text(json.dumps({"original_manifest_sha256": comparison.sha256(self.live_path)}), encoding="utf-8")
        review = {"tag": "WZAUDIT", "schema": 1, "reviewer": "synthetic scope fixture",
                  "catalog": {"path": "problems/catalog.json", "sha256": comparison.sha256(self.catalog_path), "denominator": 150},
                  "law_sources": [{"path": "docs/context.md", "sha256": "a" * 64}],
                  "records": [{"id": row["id"], "slug": row["slug"], "denominator_weight": 1,
                               "reviewed_scope": {}, "implementation": {"status": "missing"},
                               "primary_source": {"id": row["id"]},
                               "original_prediction": dict.fromkeys(("wizzy_scope", "scope_reason", "needs"))}
                              for row in self.catalog]}
        (self.suite / "results" / "scope-review-2026-10-11.json").write_text(json.dumps(review), encoding="utf-8")
        import build_manifest
        with patch.object(comparison, "family_directory", return_value=directory), patch.object(comparison, "REPO", self.suite), patch.object(comparison, "ARRAYS", directory), patch.object(build_manifest, "SUITE", self.suite), patch.object(build_manifest, "REPO", self.suite):
            before = comparison.input_bindings()
            context = self.suite / "docs" / "context.md"
            context.parent.mkdir()
            context.write_text("scope context version1", encoding="utf-8")
            created = comparison.input_bindings()
            self.assertNotEqual(before, created)
            self.assertEqual(created["docs/context.md"], comparison.sha256(context))
            context.write_text("scope context version2", encoding="utf-8")
            changed = comparison.input_bindings()
            self.assertNotEqual(created, changed)
            self.assertEqual(changed["docs/context.md"], comparison.sha256(context))

    def test_recomputed_compiler_and_run_applicability_never_transfer_old_pass(self):
        import build_manifest
        row = self.live["problems"][0]
        source = self.suite / "problems" / row["file"]
        source.write_text("fn main() {}", encoding="utf-8")
        row.update(present=True, source_sha256=comparison.sha256(source))
        run = self.suite / "results" / "run.json"
        payload = {"tag": "WZAUDIT", "schema": 2, "complete": True, "binary_stable": True,
                   "compiler_inputs_stable": True, "timeout": 60,
                   "provenance": {"source_binding": "built-from-recorded-inputs",
                                  "compiler_inputs": {"sha256": "a" * 64},
                                  "binary": {"sha256": "c" * 64}},
                   "records": [{"dir": "problems", "file": row["file"],
                                "source_sha256": row["source_sha256"], "source_stable": True,
                                "outcome": "pass", "test_count": 1}]}
        run.write_text(json.dumps(payload), encoding="utf-8")
        contract = {"original_manifest_sha256": "d" * 64, "problems": [{"id": 1}]}
        with patch.object(build_manifest, "SUITE", self.suite):
            row["verification"]["observations"] = build_manifest.load_observations([run], "a" * 64)
            self.save()
            with patch.object(comparison, "compiler_identity", return_value={"sha256": "b" * 64}):
                projection = comparison.current_applicability(contract)["selected"][0]
                self.assertEqual(projection["verification"]["status"], "not-run")
                self.assertEqual(projection["implementation_review"]["status"], "not-reviewed")
                self.assertEqual(projection["verification"]["observations"][0]["record"]["outcome"], "pass")
                self.assertFalse(projection["verification"]["observations"][0]["current_compiler"])
            with patch.object(comparison, "compiler_identity", return_value={"sha256": "a" * 64}):
                self.assertEqual(comparison.current_applicability(contract)["selected"][0]["verification"]["status"], "pass")
                run.write_bytes(run.read_bytes() + b" ")
                changed = comparison.current_applicability(contract)["selected"][0]
                self.assertEqual(changed["verification"]["status"], "not-run")
                self.assertEqual(changed["verification"]["observations"][0]["artifact_status"], "changed")
                run.unlink()
                missing = comparison.current_applicability(contract)["selected"][0]
                self.assertEqual(missing["verification"]["status"], "not-run")
                self.assertEqual(missing["verification"]["observations"][0]["artifact_status"], "missing")


if __name__ == "__main__":
    unittest.main()
