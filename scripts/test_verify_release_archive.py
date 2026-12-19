import contextlib
import io
import struct
import tarfile
import unittest
import zipfile
from pathlib import Path
from unittest.mock import patch

import verify_release_archive as checker


TAR_BINARIES = ("bin/wzi", "bin/wizrun")
ZIP_BINARIES = ("bin/wzi.exe", "bin/wizrun.exe")
DARWIN_CPUS = {
    "x86_64-apple-darwin": 0x01000007,
    "aarch64-apple-darwin": 0x0100000C,
}


def mach_o(cpu, *, magic=0xFEEDFACF, kind=2, command_bytes=24):
    subtype = 3 if cpu == 0x01000007 else 0
    header = struct.pack("<8I", magic, cpu, subtype, kind, 1, command_bytes, 0, 0)
    return header + struct.pack("<II16s", 0x1B, 24, b"fixture")


class ArchiveTest(unittest.TestCase):
    def run_checker(self, stem, archive_name, binaries):
        arguments = ["--archive", archive_name, "--stem", stem, "--source", "source"]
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

    def tar_result(self, target, modes, *, overrides=None, archive_name=None):
        stem = f"wzi-0.3.0-{target}"
        contents = dict.fromkeys((*checker.REQUIRED, *TAR_BINARIES), b"fixture")
        if target in DARWIN_CPUS:
            contents.update(dict.fromkeys(TAR_BINARIES, mach_o(DARWIN_CPUS[target])))
        contents.update(overrides or {})
        data = io.BytesIO()
        with tarfile.open(fileobj=data, mode="w:gz") as archive:
            for name, payload in contents.items():
                member = tarfile.TarInfo(f"{stem}/{name}")
                member.mode = modes.get(name, 0o644)
                member.size = len(payload)
                archive.addfile(member, io.BytesIO(payload))
        data.seek(0)
        with tarfile.open(fileobj=data, mode="r:gz") as archive:
            with patch.object(tarfile, "open", return_value=archive):
                return self.run_checker(stem, archive_name or f"{stem}.tar.gz", TAR_BINARIES)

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

    def test_darwin_rejects_wrong_cpu_in_either_member(self):
        modes = dict.fromkeys(TAR_BINARIES, 0o755)
        for target, cpu in DARWIN_CPUS.items():
            wrong_cpu = next(other_cpu for other_cpu in DARWIN_CPUS.values() if other_cpu != cpu)
            for name in TAR_BINARIES:
                with self.subTest(target=target, name=name):
                    status, output, errors = self.tar_result(
                        target, modes, overrides={name: mach_o(wrong_cpu)}
                    )
                    self.assertEqual(status, 1)
                    self.assertEqual(output, "")
                    self.assertIn(f"/{name} has Mach-O CPU 0x{wrong_cpu:08x}, expected {target}", errors)

    def test_darwin_rejects_bad_headers(self):
        target = "aarch64-apple-darwin"
        cpu = DARWIN_CPUS[target]
        modes = dict.fromkeys(TAR_BINARIES, 0o755)
        name = "bin/wizrun"
        for payload, diagnostic in (
            (mach_o(cpu)[:31], "has a truncated Mach-O header"),
            (b"\x7fELF" + bytes(64), "is not a thin 64-bit Mach-O executable"),
            (mach_o(cpu, magic=0xBEBAFECA), "is not a thin 64-bit Mach-O executable"),
            (mach_o(cpu, kind=1), "is not a thin 64-bit Mach-O executable"),
            (mach_o(0x01000012), f"has Mach-O CPU 0x01000012, expected {target}"),
            (mach_o(cpu, command_bytes=4), "has an invalid Mach-O load-command table"),
            (mach_o(cpu, command_bytes=32), "has an invalid Mach-O load-command table"),
        ):
            with self.subTest(payload=payload):
                status, output, errors = self.tar_result(target, modes, overrides={name: payload})
                self.assertEqual(status, 1)
                self.assertEqual(output, "")
                self.assertIn(f"/{name} {diagnostic}", errors)

    def test_darwin_rejects_mismatched_archive_name_and_internal_stem(self):
        status, output, errors = self.tar_result(
            "x86_64-apple-darwin",
            dict.fromkeys(TAR_BINARIES, 0o755),
            archive_name="wzi-0.3.0-aarch64-apple-darwin.tar.gz",
        )
        self.assertEqual(status, 1)
        self.assertEqual(output, "")
        self.assertIn("does not match archive stem", errors)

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
            status, output, errors = self.run_checker(stem, f"{stem}.zip", ZIP_BINARIES)
        self.assertEqual(status, 0, errors)
        self.assertIn("verified 9 members", output)


if __name__ == "__main__":
    unittest.main()
