import contextlib
import io
import re
import tempfile
import unittest
import zipfile
from pathlib import Path

import verify_release_archive as verifier
from package_release import package
from test_agent_rehearsal_workflow import jobs

REPOSITORY = Path(__file__).resolve().parents[1]
WORKFLOW = REPOSITORY / ".github/workflows/release.yml"
STEM = "wzi-0.1.0-x86_64-unknown-linux-gnu"
NATIVE_TARGETS = (
    "x86_64-unknown-linux-gnu",
    "x86_64-unknown-linux-musl",
    "aarch64-unknown-linux-gnu",
    "x86_64-apple-darwin",
    "aarch64-apple-darwin",
    "x86_64-pc-windows-msvc",
)


class ArchiveFixture(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory(prefix="release-archive-")
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.source = self.root / "source"
        self.source.mkdir()
        for name in verifier.REQUIRED:
            (self.source / name).write_bytes(f"canonical {name}\n".encode())
        self.staging = self.root / STEM
        self.staging.mkdir()
        for name in verifier.REQUIRED:
            (self.staging / name).write_bytes((self.source / name).read_bytes())
        for binary in ("wzi", "wizrun"):
            (self.staging / binary).write_bytes(b"\x7fELF binary " + binary.encode())

    def archive(self, archive_format: str) -> Path:
        suffix = ".zip" if archive_format == "zip" else ".tar.gz"
        output = self.root / f"{STEM}{suffix}"
        package(self.staging, output, archive_format)
        return output

    def verify(self, archive: Path, binaries=("wzi", "wizrun"), stem=STEM):
        return verifier.verify(archive, stem, self.source, tuple(binaries))


class VerificationTests(ArchiveFixture):
    def test_both_formats_verify_every_required_file_and_binary(self):
        for archive_format in ("zip", "tar.gz"):
            with self.subTest(archive_format):
                verified = self.verify(self.archive(archive_format))
                self.assertEqual(
                    verified,
                    [f"{STEM}/{name}" for name in verifier.REQUIRED] + [f"{STEM}/wzi", f"{STEM}/wizrun"],
                )

    def test_the_required_set_is_the_legal_material_the_notice_points_at(self):
        self.assertEqual(
            verifier.REQUIRED, ("README.md", "LICENSE-MIT", "LICENSE-APACHE", "NOTICE", "TRADEMARK.md")
        )
        for name in verifier.REQUIRED:
            self.assertTrue((REPOSITORY / name).is_file(), name)
        self.assertIn("TRADEMARK.md", (REPOSITORY / "NOTICE").read_text(encoding="utf-8"))

    def test_a_missing_legal_file_fails_in_both_formats(self):
        for missing in ("NOTICE", "TRADEMARK.md", "LICENSE-MIT"):
            (self.staging / missing).unlink()
            for archive_format in ("zip", "tar.gz"):
                with self.subTest(missing=missing, archive_format=archive_format):
                    with self.assertRaisesRegex(verifier.VerificationError, f"lacks {STEM}/{missing}"):
                        self.verify(self.archive(archive_format))
            (self.staging / missing).write_bytes((self.source / missing).read_bytes())

    def test_altered_legal_content_fails_in_both_formats(self):
        for altered in ("NOTICE", "LICENSE-APACHE", "TRADEMARK.md"):
            canonical = (self.source / altered).read_bytes()
            (self.staging / altered).write_bytes(canonical[:-1] + b"?")
            for archive_format in ("zip", "tar.gz"):
                with self.subTest(altered=altered, archive_format=archive_format):
                    with self.assertRaisesRegex(verifier.VerificationError, f"{altered} differs"):
                        self.verify(self.archive(archive_format))
            (self.staging / altered).write_bytes(canonical)

    def test_a_missing_or_empty_binary_fails(self):
        (self.staging / "wizrun").unlink()
        with self.assertRaisesRegex(verifier.VerificationError, f"lacks the binary {STEM}/wizrun"):
            self.verify(self.archive("tar.gz"))
        (self.staging / "wizrun").write_bytes(b"")
        with self.assertRaisesRegex(verifier.VerificationError, f"{STEM}/wizrun is empty"):
            self.verify(self.archive("zip"))
        (self.staging / "wizrun").write_bytes(b"binary")
        with self.assertRaisesRegex(verifier.VerificationError, "lacks the binary"):
            self.verify(self.archive("zip"), binaries=("wzi.exe", "wizrun.exe"))

    def test_members_outside_the_stem_and_unknown_formats_fail(self):
        with self.assertRaisesRegex(verifier.VerificationError, "lacks wrong-stem/README.md"):
            self.verify(self.archive("zip"), stem="wrong-stem")
        stray = self.root / "stray.zip"
        with zipfile.ZipFile(self.archive("zip")) as original, zipfile.ZipFile(stray, "w") as copy:
            for info in original.infolist():
                copy.writestr(info, original.read(info))
            copy.writestr("README.md", b"a member outside the stem")
        with self.assertRaisesRegex(verifier.VerificationError, r"outside .*: \['README.md'\]"):
            self.verify(stray)
        unknown = self.root / f"{STEM}.tgz"
        unknown.write_bytes(b"not an archive")
        with self.assertRaisesRegex(verifier.VerificationError, "unsupported archive name"):
            self.verify(unknown)

    def test_the_command_line_reports_and_exits_by_outcome(self):
        archive = self.archive("tar.gz")
        arguments = ["--archive", str(archive), "--stem", STEM, "--source", str(self.source)]
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = verifier.main(arguments + ["--binary", "wzi", "--binary", "wizrun"])
        self.assertEqual((code, err.getvalue()), (0, ""))
        self.assertEqual(out.getvalue(), f"verified 7 members of {archive.name}\n")
        (self.staging / "NOTICE").unlink()
        broken = self.archive("tar.gz")
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = verifier.main(["--archive", str(broken), "--stem", STEM, "--source", str(self.source)])
        self.assertEqual((code, out.getvalue()), (1, ""))
        self.assertIn(f"lacks {STEM}/NOTICE", err.getvalue())


class ReleaseWorkflowPackagingTests(unittest.TestCase):
    def setUp(self):
        self.source = WORKFLOW.read_text(encoding="utf-8")
        self.build = jobs(self.source)["build"]

    def test_every_native_archive_carries_and_verifies_the_legal_files(self):
        package_step = self.build[self.build.index("- name: package") :]
        package_step = package_step[: package_step.index("- name: download the checked rehearsal identity")]
        self.assertIn("cp README.md LICENSE-MIT LICENSE-APACHE NOTICE TRADEMARK.md", package_step)
        self.assertIn("python scripts/package_release.py --format", package_step)
        self.assertIn("python scripts/verify_release_archive.py", package_step)
        self.assertLess(
            package_step.index("python scripts/package_release.py"),
            package_step.index("python scripts/verify_release_archive.py"),
        )
        for flag in ("--archive", "--stem", "--source .", "--binary"):
            self.assertIn(flag, package_step)
        self.assertIn("binaries=(wzi.exe wizrun.exe)", package_step)
        self.assertIn("binaries=(wzi wizrun)", package_step)

    def test_the_verifier_covers_the_workflow_native_target_set(self):
        targets = re.findall(r"^          - target: (\S+)$", self.build, re.MULTILINE)
        self.assertEqual(tuple(targets), NATIVE_TARGETS)
        for target in targets:
            stem = f"wzi-0.1.0-{target}"
            suffix = ".zip" if "windows" in target else ".tar.gz"
            self.assertRegex(f"{stem}{suffix}", r"^wzi-0\.1\.0-[a-z0-9_-]+(\.tar\.gz|\.zip)$")


if __name__ == "__main__":
    unittest.main()
