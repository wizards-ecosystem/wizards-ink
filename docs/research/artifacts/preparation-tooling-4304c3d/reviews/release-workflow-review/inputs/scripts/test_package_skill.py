import json
import tempfile
import unittest
import zipfile
from pathlib import Path

from package_skill import build_skill_archive


class PackageSkillTests(unittest.TestCase):
    def fixture(self, parent: Path) -> Path:
        source = parent / "source"
        (source / "references").mkdir(parents=True)
        (source / "SKILL.md").write_text("---\nname: wizzy-language\n---\n", encoding="utf-8")
        (source / "references" / "metadata.json").write_text("{}\n", encoding="utf-8")
        (source / "references" / "language.md").write_text(
            "This reference tracks the unreleased repository head. The matching compiler and\naccepted decisions remain authoritative over this summary.\n",
            encoding="utf-8",
        )
        (source / "references" / "compatibility.md").write_text(
            "The repository copy tracks the unreleased source head. There is no previous public Wizzy\nlanguage level yet. Release packaging replaces `metadata.json` with the promoted\ntoolchain version, supported language level, source commit, and immutable documentation\nsnapshot.\n",
            encoding="utf-8",
        )
        return source

    def test_release_metadata_is_exact_and_archive_is_reproducible(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = self.fixture(root)
            first = root / "first.zip"
            second = root / "second.zip"
            args = (source, first, "0.1.0", ["0.1"], "a" * 40)
            build_skill_archive(*args)
            build_skill_archive(source, second, "0.1.0", ["0.1"], "a" * 40)
            self.assertEqual(first.read_bytes(), second.read_bytes())
            with zipfile.ZipFile(first) as archive:
                metadata = json.loads(
                    archive.read("wizzy-language/references/metadata.json")
                )
            self.assertEqual(metadata["skillVersion"], "0.1.0")
            self.assertEqual(metadata["supportedLanguageLevels"], ["0.1"])
            self.assertEqual(metadata["sourceCommit"], "a" * 40)

    def test_public_identity_cannot_use_placeholders(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = self.fixture(root)
            with self.assertRaisesRegex(ValueError, "released language"):
                build_skill_archive(source, root / "bad.zip", "0.1.0", ["unreleased"], "a" * 40)
            with self.assertRaisesRegex(ValueError, "40-character"):
                build_skill_archive(source, root / "bad.zip", "0.1.0", ["0.1"], "working-tree")

    def test_release_metadata_preserves_combined_prerelease_and_build(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = self.fixture(root)
            version = "1.2.3-rc.1+build.001"
            output = root / f"wizzy-language-skill-{version}.zip"
            build_skill_archive(source, output, version, ["0.1"], "a" * 40)
            with zipfile.ZipFile(output) as archive:
                metadata = json.loads(archive.read("wizzy-language/references/metadata.json"))
            self.assertEqual(metadata["skillVersion"], version)
            self.assertEqual(metadata["toolchainVersions"], [version])
            self.assertEqual(metadata["canonicalDocumentation"], f"https://wizzylang.org/versions/{version}/llms.txt")
            for invalid in ("01.0.0", "1.0.0-01", "1.0.0+build..1"):
                with self.subTest(version=invalid), self.assertRaisesRegex(ValueError, "invalid semantic version"):
                    build_skill_archive(source, root / "bad.zip", invalid, ["0.1"], "a" * 40)

    def test_release_scope_replacement_fails_closed(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = self.fixture(root)
            (source / "references" / "language.md").write_text(
                "# Changed without the generated marker\n", encoding="utf-8"
            )
            with self.assertRaisesRegex(ValueError, "release scope marker"):
                build_skill_archive(source, root / "bad.zip", "0.1.0", ["0.1"], "a" * 40)


if __name__ == "__main__":
    unittest.main()
