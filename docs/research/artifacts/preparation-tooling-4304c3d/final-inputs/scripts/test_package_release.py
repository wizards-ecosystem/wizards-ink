import os
import tarfile
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest import mock

import package_release


class PackageReleaseTests(unittest.TestCase):
    def fixture(self, parent: Path, reverse: bool) -> Path:
        root = parent / "wzi-0.0.1-test"
        root.mkdir(parents=True)
        files = [
            ("README.md", b"read me\n"),
            ("licenses/LICENSE-MIT", b"permission\n"),
            ("bin/wzi.exe", b"binary\x00payload"),
        ]
        if reverse:
            files.reverse()
        for name, content in files:
            path = root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(content)
            os.utime(path, (1_700_000_000 + len(name), 1_700_000_000 + len(name)))
        return root

    def test_archives_ignore_creation_order_and_timestamps(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            temporary = Path(temporary)
            first = self.fixture(temporary / "first", reverse=False)
            second = self.fixture(temporary / "second", reverse=True)
            for archive_format, suffix in (("tar.gz", ".tar.gz"), ("zip", ".zip")):
                first_output = temporary / f"first{suffix}"
                second_output = temporary / f"second{suffix}"
                package_release.package(first, first_output, archive_format)
                package_release.package(second, second_output, archive_format)
                self.assertEqual(first_output.read_bytes(), second_output.read_bytes())

    def test_archives_have_stable_names_metadata_and_content(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            temporary = Path(temporary)
            root = self.fixture(temporary, reverse=False)
            tar_path = temporary / "release.tar.gz"
            zip_path = temporary / "release.zip"
            package_release.package(root, tar_path, "tar.gz")
            package_release.package(root, zip_path, "zip")

            with tarfile.open(tar_path, "r:gz") as archive:
                files = {member.name: member for member in archive.getmembers()}
                binary = files[f"{root.name}/bin/wzi.exe"]
                self.assertEqual((binary.uid, binary.gid, binary.mtime, binary.mode), (0, 0, 0, 0o755))
                self.assertEqual(archive.extractfile(binary).read(), b"binary\x00payload")

            with zipfile.ZipFile(zip_path) as archive:
                self.assertIn(f"{root.name}/", archive.namelist())
                self.assertNotIn(f"{root.name}/./", archive.namelist())
                binary = archive.getinfo(f"{root.name}/bin/wzi.exe")
                self.assertEqual(binary.date_time, package_release.ZIP_EPOCH)
                self.assertEqual((binary.external_attr >> 16) & 0o777, 0o755)
                self.assertEqual(archive.read(binary), b"binary\x00payload")

    def test_output_cannot_become_an_archive_member(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = self.fixture(Path(temporary), reverse=False)
            output = root / "release.zip"

            with self.assertRaisesRegex(ValueError, "inside its input"):
                package_release.package(root, output, "zip")
            self.assertFalse(output.exists())

    def test_library_archive_formats_are_closed(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            temporary = Path(temporary)
            root = self.fixture(temporary, reverse=False)

            with self.assertRaisesRegex(ValueError, "unsupported"):
                package_release.package(root, temporary / "release", "tgz")

    def test_failed_packaging_keeps_the_previous_output_and_no_stage(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            temporary = Path(temporary)
            root = self.fixture(temporary, reverse=False)
            output = temporary / "release.zip"
            output.write_bytes(b"previous release")

            with mock.patch.object(package_release, "write_zip", side_effect=OSError("refused")):
                with self.assertRaisesRegex(OSError, "refused"):
                    package_release.package(root, output, "zip")

            self.assertEqual(output.read_bytes(), b"previous release")
            self.assertEqual(
                sorted(path.name for path in temporary.iterdir()),
                ["release.zip", root.name],
            )

    def test_an_output_hard_link_never_truncates_an_input(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            temporary = Path(temporary)
            root = self.fixture(temporary, reverse=False)
            source = root / "README.md"
            output = temporary / "release.zip"
            os.link(source, output)

            package_release.package(root, output, "zip")

            self.assertEqual(source.read_bytes(), b"read me\n")
            with zipfile.ZipFile(output) as archive:
                self.assertEqual(
                    archive.read(f"{root.name}/README.md"),
                    b"read me\n",
                )


if __name__ == "__main__":
    unittest.main()
