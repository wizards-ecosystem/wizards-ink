#!/usr/bin/env python3
"""Verify that a native release archive carries the required files byte for byte.

The archive a binary user downloads is the only copy of Wizzy some of them will
ever hold, so both licence texts, the NOTICE, the trademark policy the NOTICE
points at, the third-party inventory and notices, and the README must be inside
it and identical to the repository copies. This reads the final archive, not the
directory it was packaged from. macOS executables must also match the CPU
architecture named by the download.
"""

from __future__ import annotations

import argparse
import stat
import struct
import sys
import tarfile
import zipfile
from pathlib import Path

REQUIRED = (
    "README.md",
    "LICENSE-MIT",
    "LICENSE-APACHE",
    "NOTICE",
    "TRADEMARK.md",
    "THIRD-PARTY.md",
    "third-party-notices.txt",
)

DARWIN_CPU_TYPES = {
    "x86_64-apple-darwin": 0x01000007,
    "aarch64-apple-darwin": 0x0100000C,
}
MACH_O_HEADER64 = struct.Struct("<8I")
MH_MAGIC_64 = 0xFEEDFACF
MH_EXECUTE = 2


class VerificationError(Exception):
    pass


class Archive:
    """The regular files of a ZIP or tar.gz archive, read one member at a time."""

    def __init__(self, path: Path):
        self.path = path
        if path.name.endswith(".zip"):
            self.opened = zipfile.ZipFile(path)
            self.names = [info.filename for info in self.opened.infolist() if not info.is_dir()]
        elif path.name.endswith(".tar.gz"):
            self.opened = tarfile.open(path, "r:gz")
            self.names = []
            for member in self.opened.getmembers():
                if member.isfile():
                    self.names.append(member.name)
                elif not member.isdir():
                    raise VerificationError(f"{path.name} contains a non-regular member: {member.name}")
        else:
            raise VerificationError(f"unsupported archive name: {path.name}")

    def read(self, name: str) -> bytes:
        if isinstance(self.opened, zipfile.ZipFile):
            return self.opened.read(name)
        with self.opened.extractfile(name) as source:
            return source.read()

    def verify_executable(self, name: str) -> None:
        if isinstance(self.opened, tarfile.TarFile) and not (
            self.opened.getmember(name).mode & stat.S_IXUSR
        ):
            raise VerificationError(f"{self.path.name}: {name} is not executable by its owner")

    def close(self) -> None:
        self.opened.close()


def darwin_target(archive_name: str) -> str | None:
    if not archive_name.startswith("wzi-"):
        return None
    return next(
        (target for target in DARWIN_CPU_TYPES if archive_name.endswith(f"-{target}.tar.gz")),
        None,
    )


def verify_darwin_binary(label: str, data: bytes, target: str) -> None:
    if len(data) < MACH_O_HEADER64.size:
        raise VerificationError(f"{label} has a truncated Mach-O header")
    magic, cpu, _, kind, commands, command_bytes, _, _ = MACH_O_HEADER64.unpack_from(data)
    if magic != MH_MAGIC_64 or kind != MH_EXECUTE:
        raise VerificationError(f"{label} is not a thin 64-bit Mach-O executable for {target}")
    if cpu != DARWIN_CPU_TYPES[target]:
        raise VerificationError(f"{label} has Mach-O CPU 0x{cpu:08x}, expected {target}")
    if not commands or not 8 * commands <= command_bytes <= len(data) - MACH_O_HEADER64.size:
        raise VerificationError(f"{label} has an invalid Mach-O load-command table")


def verify(archive_path: Path, stem: str, source: Path, binaries: tuple[str, ...]) -> list[str]:
    """Returns the members verified; raises VerificationError at the first defect."""
    target = darwin_target(archive_path.name)
    if target and archive_path.name != f"{stem}.tar.gz":
        raise VerificationError(f"{archive_path.name} does not match archive stem {stem}")
    archive = Archive(archive_path)
    try:
        found = set(archive.names)
        verified = []
        for name in REQUIRED:
            member = f"{stem}/{name}"
            if member not in found:
                raise VerificationError(f"{archive_path.name} lacks {member}")
            if archive.read(member) != (source / name).read_bytes():
                raise VerificationError(
                    f"{archive_path.name}: {member} differs from the repository copy of {name}"
                )
            verified.append(member)
        for binary in binaries:
            member = f"{stem}/{binary}"
            if member not in found:
                raise VerificationError(f"{archive_path.name} lacks the binary {member}")
            archive.verify_executable(member)
            data = archive.read(member)
            label = f"{archive_path.name}: {member}"
            if not data:
                raise VerificationError(f"{label} is empty")
            if target:
                verify_darwin_binary(label, data, target)
            verified.append(member)
        outside = sorted(name for name in found if not name.startswith(f"{stem}/"))
        if outside:
            raise VerificationError(f"{archive_path.name} has members outside {stem}/: {outside}")
        return verified
    finally:
        archive.close()


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="verify the legal files and binaries inside a native release archive"
    )
    parser.add_argument("--archive", type=Path, required=True, help="the final .zip or .tar.gz")
    parser.add_argument("--stem", required=True, help="the archive's single top-level directory")
    parser.add_argument(
        "--source", type=Path, default=Path("."), help="the repository root holding the canonical files"
    )
    parser.add_argument(
        "--binary", action="append", default=[], dest="binaries", help="a binary the archive must carry"
    )
    arguments = parser.parse_args(argv)
    try:
        verified = verify(arguments.archive, arguments.stem, arguments.source, tuple(arguments.binaries))
    except VerificationError as error:
        sys.stderr.write(f"error: {error}\n")
        return 1
    sys.stdout.write(f"verified {len(verified)} members of {arguments.archive.name}\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
