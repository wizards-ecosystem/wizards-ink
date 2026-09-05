import json
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from agent_rehearsal_evidence import (
    Evidence, archive_digest, digest, distinct_paths, extract_evidence, git, read_json, relative_path,
)
from package_skill import build_skill_archive
from test_validate_agent_rehearsal import ARCHIVE, ARCHIVE_SHA, Fixture, REPOSITORY_ID, SKILL
from validate_agent_rehearsal import validate_record


REPOSITORY = Path(__file__).resolve().parents[1]


def initialize(path):
    path.mkdir()
    git(path, "init", "-q")
    for key, value in (("user.name", "Rehearsal test"), ("user.email", "test@example.invalid"),
                       ("commit.gpgsign", "false"), ("core.autocrlf", "false")):
        git(path, "config", key, value)


def commit(path):
    git(path, "add", ".")
    git(path, "commit", "-q", "-m", "synthetic test snapshot")
    return git(path, "rev-parse", "HEAD").decode().strip()


class AgentEvidenceTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.repository = self.root / "repository"
        initialize(self.repository)
        (self.repository / "trusted.txt").write_text("trusted source\n")
        self.source = commit(self.repository)
        self.fixture = Fixture(self.root, source=self.source)
        self.retained = self.repository / "evals/agents/retained/v0.1.0"
        shutil.copytree(self.fixture.root, self.retained)
        (self.repository / "trusted.txt").write_text("untrusted evidence-branch replacement\n")
        (self.repository / "validate_agent_rehearsal.py").write_text("raise RuntimeError('must never execute')\n")
        self.evidence = commit(self.repository)

    def test_separate_commit_extracts_only_expected_payload_and_keeps_source(self):
        git(self.repository, "checkout", "-q", self.source)
        record = extract_evidence(self.repository, self.evidence, "0.1.0", self.root / "extracted")
        validate_record(record, "0.1.0", self.source, self.fixture.cases, ["0.1"], SKILL, REPOSITORY_ID)
        self.assertNotEqual(self.source, self.evidence)
        self.assertEqual((self.repository / "trusted.txt").read_text(), "trusted source\n")
        self.assertFalse((record.parent / "validate_agent_rehearsal.py").exists())
        self.assertEqual(git(self.repository, "rev-parse", "HEAD").decode().strip(), self.source)

    def test_archive_digest_is_external_deterministic_and_content_sensitive(self):
        record = extract_evidence(self.repository, self.evidence, "0.1.0", self.root / "extracted")
        first = archive_digest(record.parent, self.root / "first.tar.gz")
        self.assertEqual(first, archive_digest(record.parent, self.root / "second.tar.gz"))
        self.assertNotIn("archiveSha256", read_json(record))
        record.write_text(record.read_text() + "\n")
        self.assertNotEqual(first, archive_digest(record.parent, self.root / "third.tar.gz"))

    def test_wrong_commit_type_version_and_short_sha_are_rejected(self):
        for sha, version in ((self.evidence[:12], "0.1.0"), (self.source, "9.0.0"),
                             (self.evidence, "01.0.0"), (self.evidence, "1.0.0-01"),
                             (self.evidence, "1.0.0+build..1"),
                             (git(self.repository, "rev-parse", "HEAD:trusted.txt").decode().strip(), "0.1.0")):
            with self.subTest(sha=sha, version=version), self.assertRaises(ValueError):
                extract_evidence(self.repository, sha, version, self.root / "invalid")

    def test_combined_version_survives_retention_extraction_and_candidate_validation(self):
        version = "1.2.3-rc.1+build.001"
        source = self.root / "combined"
        source.mkdir()
        fixture = Fixture(source, source=self.source, version=version)
        shutil.copytree(fixture.root, self.retained.parent / f"v{version}")
        evidence = commit(self.repository)
        record = extract_evidence(self.repository, evidence, version, self.root / "extracted-combined")
        result = validate_record(record, version, self.source, fixture.cases, ["0.1"], SKILL, REPOSITORY_ID)
        self.assertEqual(result["candidateWorkflow"]["version"], version)
        self.assertEqual(result["expectedArtifacts"][f"wzi-{version}-x86_64-unknown-linux-gnu.tar.gz"], ARCHIVE_SHA)
        self.assertEqual(result["expectedArtifacts"][f"wizzy-language-skill-{version}.zip"], SKILL)

    def test_git_symlink_and_gitlink_are_refused_before_extraction(self):
        for mode, object_id in (("120000", git(self.repository, "rev-parse", "HEAD:trusted.txt").decode().strip()),
                                ("160000", self.source)):
            with self.subTest(mode=mode):
                git(self.repository, "update-index", "--add", "--cacheinfo", f"{mode},{object_id},evals/agents/retained/v0.1.0/linked")
                git(self.repository, "commit", "-q", "-m", "synthetic non-regular input")
                sha = git(self.repository, "rev-parse", "HEAD").decode().strip()
                destination = self.root / f"invalid-{mode}"
                with self.assertRaisesRegex(ValueError, "non-regular blob"):
                    extract_evidence(self.repository, sha, "0.1.0", destination)
                self.assertFalse(destination.exists())
                git(self.repository, "update-index", "--force-remove", "evals/agents/retained/v0.1.0/linked")

    def test_unsafe_or_aliased_paths_are_rejected(self):
        for path in ("../escape", "/absolute", "a//b", "a/./b", "C:/file", "a\\b", "a/CON.txt", "a/end."):
            with self.subTest(path=path), self.assertRaisesRegex(ValueError, "unsafe"):
                relative_path(path)
        for names in (("A/file", "a/other"), ("file", "FILE")):
            with self.subTest(names=names), self.assertRaisesRegex(ValueError, "aliased"):
                distinct_paths(names)

    def test_manifest_rejects_missing_extra_reused_and_duplicate_json_files(self):
        fixture = self.fixture
        (fixture.root / "unexpected.txt").write_text("unlisted\n")
        with self.assertRaisesRegex(ValueError, "cover exactly"):
            Evidence(fixture.root, fixture.data["files"])
        (fixture.root / "unexpected.txt").unlink()
        evidence = Evidence(fixture.root, fixture.data["files"])
        transcript = fixture.data["runs"][0]["transcriptFile"]
        evidence.use(transcript, "first")
        with self.assertRaisesRegex(ValueError, "reused"):
            evidence.use(transcript, "second")
        with self.assertRaisesRegex(ValueError, "reused"):
            evidence.use(transcript)
        duplicate = self.root / "duplicate.json"
        duplicate.write_text('{"schemaVersion":2,"schemaVersion":1}')
        with self.assertRaisesRegex(ValueError, "duplicate JSON"):
            read_json(duplicate)


class AgentEvidenceCommandTests(unittest.TestCase):
    def test_real_fetch_preserves_crlf_uses_trusted_source_and_allows_manual_builds(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            origin = root / "origin"
            initialize(origin)
            shutil.copyfile(REPOSITORY / ".gitignore", origin / ".gitignore")
            shutil.copyfile(REPOSITORY / ".gitattributes", origin / ".gitattributes")
            scripts = origin / "scripts"
            scripts.mkdir()
            for name in ("validate_agent_rehearsal.py", "agent_rehearsal_evidence.py", "package_release.py", "package_skill.py", "release_artifacts.py", "release_version.py"):
                shutil.copyfile(REPOSITORY / "scripts" / name, scripts / name)
            shutil.copytree(REPOSITORY / "skills/wizzy-language", origin / "skills/wizzy-language")
            seed = root / "seed"
            seed.mkdir()
            cases = Fixture(seed).cases
            (origin / "evals/agents").mkdir(parents=True)
            shutil.copyfile(cases, origin / "evals/agents/cases.json")
            source = commit(origin)
            archive = root / "skill.zip"
            build_skill_archive(origin / "skills/wizzy-language", archive, "0.1.0", ["0.1"], source)
            fixture_root = root / "fixture"
            fixture_root.mkdir()
            fixture = Fixture(fixture_root, source=source, skill=digest(archive))
            run = fixture.data["runs"][0]
            crlf_transcript = b"Synthetic complete transcript.\r\nSecond retained line.\r\n"
            (fixture.root / run["transcriptFile"]).write_bytes(crlf_transcript)
            fixture.grade(run, lambda grade: grade.update(inputs=fixture.inputs(run)))
            shutil.copytree(fixture.root, origin / "evals/agents/retained/v0.1.0")
            (scripts / "validate_agent_rehearsal.py").write_text("raise RuntimeError('evidence code executed')\n")
            (origin / "evals/agents/cases.json").write_text("{}")
            git(origin, "config", "core.autocrlf", "true")
            evidence = commit(origin)
            self.assertEqual(git(origin, "show", f"{evidence}:evals/agents/retained/v0.1.0/{run['transcriptFile']}"), crlf_transcript)
            checkout = root / "checkout"
            git(root, "clone", "--quiet", str(origin), str(checkout))
            git(checkout, "checkout", "--quiet", source)
            summary = root / "summary.json"
            command = [sys.executable, str(checkout / "scripts/validate_agent_rehearsal.py"),
                       "--repository", str(checkout), "--version", "0.1.0", "--commit", source,
                       "--language-level", "0.1", "--summary", str(summary), "--release-repository", REPOSITORY_ID]
            result = subprocess.run(command + ["--required", "--evidence-commit", evidence], capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            data = read_json(summary)
            self.assertEqual(data["status"], "verified")
            self.assertEqual(data["evidenceCommit"], evidence)
            self.assertEqual(len(data["archiveSha256"]), 64)
            self.assertEqual(data["expectedArtifacts"][ARCHIVE], ARCHIVE_SHA)
            self.assertEqual(data["expectedArtifacts"]["wizzy-language-skill-0.1.0.zip"], digest(archive))
            self.assertEqual(data["candidateWorkflow"]["sourceCommit"], source)
            self.assertEqual(data["candidateWorkflow"]["repository"], REPOSITORY_ID)
            self.assertEqual(git(checkout, "rev-parse", "HEAD").decode().strip(), source)
            ignored_output = checkout / "target" / "agent-summary.json"
            ignored_output.parent.mkdir()
            ignored_output.write_text("{}")
            result = subprocess.run(command + ["--required", "--evidence-commit", evidence], capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            result = subprocess.run(command + ["--commit", evidence, "--required", "--evidence-commit", evidence], capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("trusted checkout is not the release source", result.stderr)
            for relative in ("evals/agents/cases.json", "skills/wizzy-language/SKILL.md"):
                with self.subTest(dirty_source=relative):
                    path = checkout / relative
                    original = path.read_bytes()
                    path.write_bytes(original + b"\nlocal source edit\n")
                    result = subprocess.run(command + ["--required", "--evidence-commit", evidence], capture_output=True, text=True)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn("trusted release checkout is dirty", result.stderr)
                    path.write_bytes(original)
            ignored_skill = checkout / "skills/wizzy-language" / "synthetic.key"
            ignored_skill.write_text("synthetic untracked payload\n")
            self.assertFalse(git(checkout, "status", "--porcelain", "--untracked-files=all"))
            result = subprocess.run(command + ["--required", "--evidence-commit", evidence], capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("trusted skill source contains untracked payloads", result.stderr)
            ignored_skill.unlink()
            for arguments, expected in (([], 0), (["--required"], 1), (["--version", "01.0.0"], 1),
                                        (["--evidence-commit", "main"], 1),
                                        (["--required", "--evidence-commit", source], 1)):
                with self.subTest(arguments=arguments):
                    summary.unlink(missing_ok=True)
                    result = subprocess.run(command + arguments, capture_output=True, text=True)
                    self.assertEqual(result.returncode, expected, result.stderr)
                    if expected == 0:
                        self.assertEqual(read_json(summary)["status"], "not-required-unverified")
                    else:
                        self.assertFalse(summary.exists())


if __name__ == "__main__":
    unittest.main()
