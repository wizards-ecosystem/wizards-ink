"""WZAUDIT: review identities and retained executable provenance remain separate."""
import copy
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import build_manifest
import evidence
from retained import needs_retained


class ReviewTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.suite = Path(self.temporary.name)
        self.results = self.suite / "results"
        self.results.mkdir()
        self.problems = self.suite / "problems"
        self.problems.mkdir()
        self.source = self.problems / "lc0001_one.wzi"
        self.source.write_text("reviewed source", encoding="utf-8")
        self.catalog = [{"id": 1, "slug": "one", "title": "One", "category": "Values", "wizzy_scope": "in", "scope_reason": "value model", "needs": []}]
        self.catalog_path = self.problems / "catalog.json"
        evidence.write_json(self.catalog_path, {"problems": self.catalog})
        self.root_patch = patch.object(build_manifest, "SUITE", self.suite)
        self.root_patch.start()
        self.addCleanup(self.root_patch.stop)

    def implementation_review(self, name="review-2026-09-05.json"):
        payload = {"tag": "WZAUDIT", "schema": 1, "reviewer": "independent reader", "reviews": [
            {"id": 1, "file": "problems/" + self.source.name, "source_sha256": evidence.sha256(self.source),
             "current_runtime_verification": {"status": "pass"}},
        ]}
        evidence.write_json(self.results / name, payload)
        return payload

    def entries(self):
        _, reviews = build_manifest.load_reviews(self.results, self.catalog_path)
        return build_manifest.build_entries([], self.catalog, self.problems, reviews=reviews)

    def test_current_static_review_never_becomes_executable_verification(self):
        self.implementation_review()
        entry = self.entries()[0]
        self.assertEqual(entry["implementation_review"]["status"], "current-source-reviewed")
        self.assertEqual(entry["verification"]["status"], "not-run")
        self.assertEqual(entry["authoring"]["reported_status"], "unreported")
        self.source.write_text("changed source", encoding="utf-8")
        entry = self.entries()[0]
        self.assertEqual(entry["implementation_review"]["status"], "review-inputs-changed")
        self.assertFalse(entry["implementation_review"]["observations"][0]["current_source"])
        self.assertEqual(entry["verification"]["status"], "not-run")

    def test_only_bounded_review_record_names_are_discovered(self):
        for name in ["author-batch3-2026-09-05.json", "review-run-lc0001-2026-09-05.json", "review-checkpoint-2026-09-05.json"]:
            self.implementation_review(name)
        artifacts, reviews = build_manifest.load_reviews(self.results, self.catalog_path)
        self.assertEqual((artifacts, reviews), ([], []))
        self.implementation_review("review-batch4-2026-09-05.json")
        artifacts, reviews = build_manifest.load_reviews(self.results, self.catalog_path)
        self.assertEqual(len(artifacts), 1)
        self.assertEqual(len(reviews), 1)

    def test_review_schema_source_hash_and_id_are_validated(self):
        original = self.implementation_review()
        for field, value in [("id", 2), ("source_sha256", None), ("file", "../lc0001_one.wzi")]:
            malformed = copy.deepcopy(original)
            malformed["reviews"][0][field] = value
            evidence.write_json(self.results / "review-2026-09-05.json", malformed)
            with self.subTest(field=field), self.assertRaises(ValueError):
                self.entries()
        original["schema"] = True
        evidence.write_json(self.results / "review-2026-09-05.json", original)
        with self.assertRaises(ValueError):
            self.entries()

    def test_scope_freshness_tracks_context_and_implementation_snapshot(self):
        law = self.suite / "law.md"
        law.write_text("decided model", encoding="utf-8")
        row = dict(self.catalog[0], primary_source={"id": 1}, denominator_weight=1,
                   original_prediction={key: self.catalog[0][key] for key in ("wizzy_scope", "scope_reason", "needs")},
                   reviewed_scope={"disposition": "value-candidate"},
                   implementation={"status": "present-not-credited-by-scope-review", "path": "problems/" + self.source.name, "sha256": evidence.sha256(self.source)})
        payload = {"tag": "WZAUDIT", "schema": 1, "reviewer": "scope reader", "records": [row],
                   "catalog": {"path": "problems/catalog.json", "sha256": evidence.sha256(self.catalog_path), "denominator": 1},
                   "law_sources": [{"path": "law.md", "sha256": evidence.sha256(law)}]}
        evidence.write_json(self.results / "scope-review-2026-09-05.json", payload)
        with patch.object(build_manifest, "REPO", self.suite):
            self.assertEqual(self.entries()[0]["scope_review"]["status"], "current-inputs-reviewed")
            law.write_text("changed model", encoding="utf-8")
            changed = self.entries()[0]
            self.assertEqual(changed["scope_review"]["status"], "review-inputs-changed")
            self.assertTrue(changed["scope_review"]["observations"][0]["catalog_row_matches"])
            self.assertFalse(changed["scope_review"]["observations"][0]["context_matches"])
            self.assertEqual(changed["implementation_review"]["status"], "not-reviewed")
            law.write_text("decided model", encoding="utf-8")
            self.source.write_text("new implementation", encoding="utf-8")
            changed = self.entries()[0]
            self.assertEqual(changed["scope_review"]["status"], "review-inputs-changed")
            self.assertTrue(changed["scope_review"]["observations"][0]["context_matches"])
            self.assertFalse(changed["scope_review"]["observations"][0]["implementation_snapshot_matches"])

    def test_missing_or_modified_run_artifact_cannot_keep_a_current_pass(self):
        run = self.results / "run.json"
        payload = {"tag": "WZAUDIT", "schema": 2, "complete": True, "binary_stable": True, "compiler_inputs_stable": True, "timeout": 120,
                   "provenance": {"source_binding": "built-from-recorded-inputs", "compiler_inputs": {"sha256": "compiler"}, "binary": {"sha256": "binary"}},
                   "records": [{"dir": "problems", "file": self.source.name, "source_sha256": evidence.sha256(self.source), "source_stable": True, "outcome": "pass", "test_count": 1}]}
        evidence.write_json(run, payload)
        old = build_manifest.load_observations([run], "compiler")
        refreshed = build_manifest.refresh_observations(old, "compiler")
        entries = build_manifest.build_entries([], self.catalog, self.problems, observations=refreshed)
        self.assertEqual(entries[0]["verification"]["status"], "pass")
        corrupted_cache = copy.deepcopy(old)
        corrupted_cache[0]["record"]["outcome"] = "tests-failed"
        self.assertEqual(build_manifest.refresh_observations(corrupted_cache, "compiler")[0]["record"]["outcome"], "pass")
        payload["records"][0]["outcome"] = "tests-failed"
        evidence.write_json(run, payload)
        for status in ("changed", "missing"):
            if status == "missing":
                run.unlink()
            refreshed = build_manifest.refresh_observations(old, "compiler")
            self.assertEqual(refreshed[0]["artifact_status"], status)
            entries = build_manifest.build_entries([], self.catalog, self.problems, observations=refreshed)
            self.assertEqual(entries[0]["verification"]["status"], "not-run")
        self.assertTrue(old[0]["current_compiler"])

    def test_longer_budget_pass_retains_original_timeout_and_budget_identity(self):
        run = self.results / "original.json"
        extended = self.results / "extended.json"
        payload = {"tag": "WZAUDIT", "schema": 2, "complete": True, "binary_stable": True, "compiler_inputs_stable": True,
                   "timeout": 120, "provenance": {"source_binding": "built-from-recorded-inputs", "compiler_inputs": {"sha256": "compiler"}},
                   "records": [{"dir": "problems", "file": self.source.name, "source_sha256": evidence.sha256(self.source),
                                "source_stable": True, "outcome": "timeout"}]}
        evidence.write_json(run, payload)
        payload["timeout"] = 600
        payload["records"][0]["outcome"] = "pass"
        evidence.write_json(extended, payload)
        observations = build_manifest.load_observations([run, extended], "compiler")
        observations[1]["timeout_seconds"] = 120
        observations = build_manifest.refresh_observations(observations, "compiler")
        entries = build_manifest.build_entries([], self.catalog, self.problems, observations=observations)
        verification = entries[0]["verification"]
        self.assertEqual((verification["status"], verification["timeout_seconds"]), ("pass", 600))
        self.assertEqual([(row["record"]["outcome"], row["timeout_seconds"]) for row in verification["observations"]],
                         [("timeout", 120), ("pass", 600)])
        summary = build_manifest.summarize(entries)
        self.assertIn("pass at 600s: 1", summary)
        self.assertNotIn("pass at 120s", summary)
        self.assertIn("| pass | 600 |", summary)
        changed = build_manifest.refresh_observations(observations, "new-compiler")
        verification = build_manifest.build_entries([], self.catalog, self.problems, observations=changed)[0]["verification"]
        self.assertEqual((verification["status"], verification["timeout_seconds"]), ("not-run", None))
        for invalid in (None, True, 0, -1, "600", float("nan"), float("inf")):
            payload["timeout"] = invalid
            evidence.write_json(extended, payload)
            with self.subTest(budget=invalid), self.assertRaisesRegex(ValueError, "process budget"):
                build_manifest.load_observations([extended], "compiler")


class ScopeIdentityTests(unittest.TestCase):
    @needs_retained
    def test_all_150_catalog_identities_and_original_predictions_remain_joined(self):
        suite = evidence.SUITE
        catalog_path = suite / "problems" / "catalog.json"
        catalog = json.loads(catalog_path.read_text(encoding="utf-8"))["problems"]
        original = json.loads((suite / "results" / "scope-review-2026-09-05.json").read_text(encoding="utf-8"))
        with tempfile.TemporaryDirectory() as directory:
            results = Path(directory)
            evidence.write_json(results / "scope-review-2026-09-05.json", original)
            with patch.object(build_manifest, "SUITE", results):
                _, reviews = build_manifest.load_reviews(results, catalog_path)
            entries = build_manifest.build_entries([], catalog, suite / "problems", reviews=reviews)
            self.assertEqual(len(entries), 150)
            self.assertEqual({entry["id"] for entry in entries}, {row["id"] for row in original["records"]})
            for entry in entries:
                rows = entry["scope_review"]["observations"]
                self.assertEqual(len(rows), 1)
                self.assertTrue(rows[0]["catalog_row_matches"])
                self.assertEqual(rows[0]["record"]["denominator_weight"], 1)
                self.assertEqual(entry["implementation_review"]["status"], "not-reviewed")
                self.assertEqual(entry["verification"]["status"], "not-run")
            malformed = copy.deepcopy(original)
            malformed["records"][1] = malformed["records"][0]
            evidence.write_json(results / "scope-review-2026-09-05.json", malformed)
            with patch.object(build_manifest, "SUITE", results), self.assertRaises(ValueError):
                build_manifest.load_reviews(results, catalog_path)


if __name__ == "__main__":
    unittest.main()
