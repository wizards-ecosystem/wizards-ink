import contextlib
import io
import tarfile
import unittest
import zipfile
from pathlib import Path
from unittest.mock import patch

import verify_release_archive as checker


TAR_BINARIES = ("bin/wzi", "bin/wizrun")
ZIP_BINARIES = ("bin/wzi.exe", "bin/wizrun.exe")


class ArchiveTest(unittest.TestCase):
    def run_checker(self, stem, suffix, binaries):
        arguments = ["--archive", stem + suffix, "--stem", stem, "--source", "source"]
        for name in binaries:
            arguments.extend(["--binary", name])
        output, errors = io.StringIO(), io.StringIO()
        with (
            patch.object(Path, "read_bytes", return_value=b"fixture"),
            contextlib.redirect_stdout(output),
            contextlib.redirect_stderr(errors),
        ):
            status = checker.main(arguments)
        return status, output.getvalue(), errors.getvalue()

    def tar_result(self, target, modes):
        stem = f"wzi-0.3.0-{target}"
        data = io.BytesIO()
        with tarfile.open(fileobj=data, mode="w:gz") as archive:
            for name in (*checker.REQUIRED, *TAR_BINARIES):
                member = tarfile.TarInfo(f"{stem}/{name}")
                member.mode = modes.get(name, 0o644)
                member.size = len(b"fixture")
                archive.addfile(member, io.BytesIO(b"fixture"))
        data.seek(0)
        with tarfile.open(fileobj=data, mode="r:gz") as archive:
            with patch.object(tarfile, "open", return_value=archive):
                return self.run_checker(stem, ".tar.gz", TAR_BINARIES)

    def test_linux_and_macos_tars_pass(self):
        for target in (
            "x86_64-unknown-linux-gnu",
            "x86_64-unknown-linux-musl",
            "aarch64-unknown-linux-gnu",
            "x86_64-apple-darwin",
            "aarch64-apple-darwin",
        ):
            with self.subTest(target=target):
                status, output, errors = self.tar_result(target, dict.fromkeys(TAR_BINARIES, 0o755))
                self.assertEqual(status, 0, errors)
                self.assertIn("verified 9 members", output)

    def test_unix_both_binary_members_require_owner_execution(self):
        for name, mode in (("bin/wzi", 0o644), ("bin/wizrun", 0o644), ("bin/wizrun", 0o654)):
            with self.subTest(name=name, mode=oct(mode)):
                modes = dict.fromkeys(TAR_BINARIES, 0o755)
                modes[name] = mode
                status, output, errors = self.tar_result("aarch64-apple-darwin", modes)
                self.assertEqual(status, 1)
                self.assertEqual(output, "")
                self.assertIn(f"/{name} is not executable by its owner", errors)

    def test_windows_zip_continues_to_accept_binaries_without_unix_mode(self):
        stem = "wzi-0.3.0-x86_64-pc-windows-msvc"
        data = io.BytesIO()
        with zipfile.ZipFile(data, "w") as archive:
            for name in (*checker.REQUIRED, *ZIP_BINARIES):
                info = zipfile.ZipInfo(f"{stem}/{name}")
                info.create_system = 0
                info.external_attr = 0x20
                archive.writestr(info, b"fixture")
        data.seek(0)
        with patch.object(zipfile.io, "open", return_value=data):
            status, output, errors = self.run_checker(stem, ".zip", ZIP_BINARIES)
        self.assertEqual(status, 0, errors)
        self.assertIn("verified 9 members", output)


if __name__ == "__main__":
    unittest.main()
