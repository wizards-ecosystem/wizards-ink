import hashlib
import json
import tempfile
import unittest
from pathlib import Path

from agent_rehearsal_evidence import digest
from release_artifacts import archives, capture, checksums, compare
from test_validate_agent_rehearsal import ARCHIVE, ARCHIVE_SHA, Fixture, REPOSITORY_ID, SOURCE


EVIDENCE = "e" * 40
SKILL_NAME = "wizzy-language-skill-0.1.0.zip"


class ReleaseArtifactTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.dist = self.root / "dist"
        self.dist.mkdir()
        (self.dist / ARCHIVE).write_bytes(b"synthetic native archive bytes\r\n")
        (self.dist / SKILL_NAME).write_bytes(b"synthetic skill archive bytes\n")
        self.provenance = self.root / "candidate-build.json"
        self.expected = capture(self.dist, self.provenance, "0.1.0", SOURCE, ["0.1"], REPOSITORY_ID, 10, 1, "workflow_dispatch")
        self.summary = self.root / "summary.json"
        self.record = {"schemaVersion": 1, "sourceCommit": SOURCE, "version": "0.1.0",
                       "status": "verified", "evidenceCommit": EVIDENCE, "archiveSha256": "f" * 64,
                       "expectedArtifacts": self.expected, "candidateWorkflow": json.loads(self.provenance.read_text())}
        self.write_summary()

    def write_summary(self):
        self.summary.write_text(json.dumps(self.record), encoding="utf-8")

    def compare(self, **options):
        return compare(self.dist, self.summary, "0.1.0", SOURCE, EVIDENCE, **options)

    def test_capture_binds_exact_bytes_and_excludes_workflow_metadata_from_checksums(self):
        self.assertEqual(self.expected[ARCHIVE], hashlib.sha256(b"synthetic native archive bytes\r\n").hexdigest())
        self.assertEqual(checksums(self.dist / "SHA256SUMS", "0.1.0"), self.expected)
        self.assertEqual(set(archives(self.dist, "0.1.0")), {ARCHIVE, SKILL_NAME})
        self.assertFalse((self.dist / self.provenance.name).exists())
        previous_manifest = (self.dist / "SHA256SUMS").read_bytes()
        previous_provenance = self.provenance.read_bytes()
        capture(self.dist, self.provenance, "0.1.0", SOURCE, ["0.1"], REPOSITORY_ID, 11, 2, "workflow_dispatch")
        self.assertEqual((self.dist / "SHA256SUMS").read_bytes(), previous_manifest)
        self.assertNotEqual(self.provenance.read_bytes(), previous_provenance)
        with self.assertRaisesRegex(ValueError, "outside the public artifact"):
            capture(self.dist, self.dist / "provenance.json", "0.1.0", SOURCE, ["0.1"], REPOSITORY_ID, 10, 1, "workflow_dispatch")

    def test_exact_set_passes_and_changed_bytes_fail_without_normalization(self):
        self.assertTrue(self.compare())
        (self.dist / ARCHIVE).write_bytes(b"synthetic native archive bytes\n")
        with self.assertRaisesRegex(ValueError, "archive bytes differ"):
            self.compare()

    def test_archive_capture_and_comparison_preserve_plus_in_version_names(self):
        for version in ("1.2.3-rc.1+build.001", "1.2.3+build-with-hyphens"):
            with self.subTest(version=version):
                dist = self.root / version
                dist.mkdir()
                native = f"wzi-{version}-x86_64-unknown-linux-gnu.tar.gz"
                skill = f"wizzy-language-skill-{version}.zip"
                (dist / native).write_bytes(b"synthetic native")
                (dist / skill).write_bytes(b"synthetic skill")
                expected = capture(dist, self.provenance, version, SOURCE, ["0.1"], REPOSITORY_ID, 10, 1, "workflow_dispatch")
                self.assertEqual(set(expected), {native, skill})
                self.assertEqual(checksums(dist / "SHA256SUMS", version), expected)
                self.record.update(version=version, expectedArtifacts=expected,
                                   candidateWorkflow=json.loads(self.provenance.read_text()))
                self.write_summary()
                self.assertTrue(compare(dist, self.summary, version, SOURCE, EVIDENCE))
                (dist / native).rename(dist / native.replace("+", "x"))
                with self.assertRaisesRegex(ValueError, "unexpected release artifact"):
                    compare(dist, self.summary, version, SOURCE, EVIDENCE)

    def test_missing_extra_and_nested_archives_fail_the_complete_barrier(self):
        (self.dist / ARCHIVE).unlink()
        with self.assertRaisesRegex(ValueError, "archive set mismatch"):
            self.compare()
        self.assertTrue(self.compare(subset=True))
        extra = self.dist / "wzi-0.1.0-another-target.zip"
        extra.write_bytes(b"unrehearsed")
        with self.assertRaisesRegex(ValueError, "archive set mismatch"):
            self.compare(subset=True)
        extra.unlink()
        (self.dist / "nested").mkdir()
        with self.assertRaisesRegex(ValueError, "non-regular"):
            self.compare()

    def test_missing_expected_archive_is_not_hidden_by_matching_subset(self):
        self.record["expectedArtifacts"]["wzi-0.1.0-another-target.zip"] = "a" * 64
        self.write_summary()
        self.assertTrue(self.compare(subset=True))
        with self.assertRaisesRegex(ValueError, "archive set mismatch"):
            self.compare()

    def test_unverified_summary_needs_explicit_private_or_manual_mode(self):
        self.record.update(status="not-required-unverified", evidenceCommit=None, archiveSha256=None,
                           expectedArtifacts=None, candidateWorkflow=None)
        self.write_summary()
        with self.assertRaisesRegex(ValueError, "cannot authorize public"):
            compare(self.dist, self.summary, "0.1.0", SOURCE, "")
        self.assertFalse(compare(self.dist, self.summary, "0.1.0", SOURCE, "", allow_unverified=True))
        with self.assertRaisesRegex(ValueError, "cannot authorize public"):
            self.compare(allow_unverified=True)
        self.record["expectedArtifacts"] = self.expected
        self.write_summary()
        with self.assertRaisesRegex(ValueError, "verified evidence claims"):
            compare(self.dist, self.summary, "0.1.0", SOURCE, "", allow_unverified=True)

    def test_stale_source_version_evidence_and_unknown_status_fail(self):
        for field, value, message in (("sourceCommit", "a" * 39 + "b", "source mismatch"),
                                      ("version", "0.2.0", "version mismatch"),
                                      ("evidenceCommit", "f" * 40, "evidence commit mismatch"),
                                      ("status", "claimed-good", "verification status")):
            with self.subTest(field=field):
                previous = self.record[field]
                self.record[field] = value
                self.write_summary()
                with self.assertRaisesRegex(ValueError, message):
                    self.compare()
                self.record[field] = previous

    def test_checksum_parser_rejects_aliases_duplicates_traversal_and_wrong_versions(self):
        path = self.root / "bad-checksums"
        for source in (f"{'a' * 64}  ../escape.zip\n", f"{'a' * 64}  wzi-0.2.0-target.zip\n",
                       f"{'a' * 64}  {ARCHIVE}\n{'b' * 64}  {ARCHIVE}\n", f"short  {ARCHIVE}\n"):
            with self.subTest(source=source):
                path.write_text(source)
                with self.assertRaises(ValueError):
                    checksums(path, "0.1.0")


class RetainedCandidateTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.fixture = Fixture(Path(self.temporary.name))

    def provenance(self, change):
        fixture = self.fixture
        name = fixture.data["candidate"]["provenanceFile"]
        value = json.loads((fixture.root / name).read_text())
        change(value)
        fixture.write(name, value)
        fixture.refresh()

    def test_validator_exports_the_original_manifest_and_run_identity(self):
        result = self.fixture.validate()
        self.assertEqual(result["expectedArtifacts"][ARCHIVE], ARCHIVE_SHA)
        self.assertEqual(result["candidateWorkflow"]["runId"], 1)
        self.assertEqual(result["candidateWorkflow"]["sourceCommit"], SOURCE)

    def test_candidate_provenance_must_match_the_official_manual_workflow_at_source(self):
        for field, value, message in (("sourceCommit", "f" * 40, "source mismatch"),
                                      ("repository", "different/repository", "repository mismatch"),
                                      ("workflow", ".github/workflows/unrelated.yml", "official release workflow"),
                                      ("event", "push", "official manual build"),
                                      ("runId", True, "run identity"),
                                      ("languageLevels", ["0.2"], "language levels mismatch")):
            with self.subTest(field=field):
                original = json.loads((self.fixture.root / "candidate/workflow.json").read_text())[field]
                self.provenance(lambda record: record.update({field: value}))
                with self.assertRaisesRegex(ValueError, message):
                    self.fixture.validate()
                self.provenance(lambda record: record.update({field: original}))

    def test_toolchain_archive_and_archive_digest_cannot_drift_from_retained_map(self):
        self.fixture.data["toolchains"][0]["candidateArchive"] = SKILL_NAME
        self.fixture.refresh()
        with self.assertRaisesRegex(ValueError, "retained compiler archive"):
            self.fixture.validate()
        self.fixture.data["toolchains"][0]["candidateArchive"] = ARCHIVE
        build = json.loads((self.fixture.root / "build.json").read_text())
        build["artifact"]["sha256"] = "f" * 64
        self.fixture.write("build.json", build)
        self.fixture.refresh()
        with self.assertRaisesRegex(ValueError, "retained candidate archive"):
            self.fixture.validate()

    def test_rehashed_manifest_must_match_provenance_and_trusted_skill_packaging(self):
        fixture = self.fixture
        path = fixture.root / "candidate/SHA256SUMS"
        path.write_text(path.read_text().replace(fixture.skill, "f" * 64))
        fixture.refresh()
        with self.assertRaisesRegex(ValueError, "provenance checksum digest"):
            fixture.validate()
        self.provenance(lambda record: record.update(checksumsSha256=digest(path)))
        with self.assertRaisesRegex(ValueError, "trusted source packaging"):
            fixture.validate()


if __name__ == "__main__":
    unittest.main()
