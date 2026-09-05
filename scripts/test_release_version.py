import subprocess
import sys
import unittest
from pathlib import Path

from release_version import parse_version, release_identity


class ReleaseVersionTests(unittest.TestCase):
    def test_semver_identifiers_preserve_prerelease_and_build_separately(self):
        for value, prerelease, build in (
            ("0.0.0", None, None),
            ("1.0.0-0.3.7", "0.3.7", None),
            ("1.0.0-x-y-z.--", "x-y-z.--", None),
            ("1.0.0-01a", "01a", None),
            ("1.0.0+001", None, "001"),
            ("1.0.0+build-with-hyphens", None, "build-with-hyphens"),
            ("1.0.0-rc.1+exp.sha.5114f85", "rc.1", "exp.sha.5114f85"),
            ("1.0.0-alpha+001", "alpha", "001"),
        ):
            with self.subTest(value=value):
                parsed = parse_version(value)
                self.assertEqual((parsed.value, parsed.prerelease, parsed.build), (value, prerelease, build))
        self.assertEqual(parse_version("1" * 5000 + ".0.0").prerelease, None)

    def test_invalid_core_numeric_prerelease_and_empty_identifiers_fail(self):
        for value in (
            "01.0.0", "1.01.0", "1.0.01", "1.0.0-01", "1.0.0-rc.01",
            "1.0.0-", "1.0.0+", "1.0.0-alpha..1", "1.0.0-alpha.",
            "1.0.0+build..1", "1.0.0+.build", "1.0.0+build.",
            "1.0.0+one+two", "1.0.0-rc_1", "1.0.0+build_1", "1.0.0-alpha/1",
            "1.0.0-\u03b1", "1.0.\u0661", "1.0.0-\u0661", "1.0.0+\u0661",
            "v1.0.0", "1.0", "1.0.0.0", "1.0.0\n", " 1.0.0", "", None, True,
        ):
            with self.subTest(value=value), self.assertRaisesRegex(ValueError, "invalid semantic version"):
                parse_version(value)

    def test_tag_requires_exact_manifest_identity_including_build_metadata(self):
        value = "1.0.0-rc.1+build.001"
        self.assertEqual(release_identity(f"v{value}", value).value, value)
        for tag, manifest in ((value, value), (f"vv{value}", value), (f"v{value}", "1.0.0-rc.1"),
                              (f"v{value}", "1.0.0-rc.1+build.002"), ("v01.0.0", "01.0.0")):
            with self.subTest(tag=tag, manifest=manifest), self.assertRaises(ValueError):
                release_identity(tag, manifest)

    def test_workflow_command_reports_only_the_validated_prerelease_component(self):
        command = [sys.executable, str(Path(__file__).with_name("release_version.py"))]
        for version, expected in (("1.0.0", "false"), ("1.0.0+build-with-hyphens", "false"),
                                  ("1.0.0-rc.1+build.001", "true")):
            with self.subTest(version=version):
                result = subprocess.run(command + ["--tag", f"v{version}", "--version", version],
                                        capture_output=True, text=True)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(result.stdout.strip(), expected)
        result = subprocess.run(command + ["--tag", "v1.0.0-01", "--version", "1.0.0-01"],
                                capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, "")


if __name__ == "__main__":
    unittest.main()
