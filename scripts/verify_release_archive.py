#!/usr/bin/env python3
"""Verify that a native release archive carries the required files byte for byte.

The archive a binary user downloads is the only copy of Wizzy some of them will
ever hold, so both licence texts, the NOTICE, the trademark policy the NOTICE
points at, the third-party inventory and notices, and the README must be inside
it and identical to the repository copies. So must the standard library and the
agent skill, which the compiler reads from the tree beside it. This reads the
final archive, not the directory it was packaged from.
"""

from __future__ import annotations

import argparse
import stat
import sys
import tarfile
from pathlib import Path

from toolchain import RUNTIME_ARCHIVES, TARGETS, standard_sources

LINK_TARGET = TARGETS["Linux", "x86_64"]
REQUIRED = (
    "README.md",
    "LICENSE-MIT",
    "LICENSE-APACHE",
    "NOTICE",
    "TRADEMARK.md",
    "THIRD-PARTY.md",
    "third-party-notices.txt",
)

# The Rust frontend's panic locations name its source, and only the compiler written in Wizzy has this command.
RUST_FRONTEND = b"crates/wizc/src/"
WIZZY_FRONTEND = b"project-image"
EXECUTABLES = ("bin/wzi", "bin/wizrun", "bin/wizfiles", "lib/wizzy/bin/wizhost", "lib/wizzy/bin/rust-lld")
TOOLCHAIN = (
    "lib/wizzy/toolchain.toml",
    "lib/wizzy/COPYRIGHT.html",
    "lib/wizzy/COPYRIGHT-library.html",
    *(f"lib/wizzy/{LINK_TARGET}/{name}" for name in RUNTIME_ARCHIVES.values()),
)


class VerificationError(Exception):
    pass


def canonical(source: Path) -> dict[str, Path]:
    """The members an archive must hold, each with its repository copy."""
    skill = source / "crates" / "wzi" / "skill"
    return {
        **{name: source / name for name in REQUIRED},
        **{f"lib/wizzy/std/{path.name}": path for path in standard_sources(source)},
        **{f"lib/wizzy/skill/{path.relative_to(skill).as_posix()}": path
           for path in sorted(skill.rglob("*")) if path.is_file()},
    }


def verify(archive_path: Path, stem: str, source: Path) -> int:
    """Returns the number of members verified; raises VerificationError at the first defect."""
    if archive_path.name != f"{stem}.tar.gz":
        raise VerificationError(f"{archive_path.name} does not match archive stem {stem}")
    with tarfile.open(archive_path, "r:gz") as archive:
        members = {}
        seen = set()
        for member in archive.getmembers():
            if not member.isdir() and not member.isfile():
                raise VerificationError(f"{archive_path.name} contains a non-regular member: {member.name}")
            root, _, relative = member.name.partition("/")
            if root != stem or (not relative and not member.isdir()) or (
                relative and any(part in {"", ".", ".."} for part in relative.split("/"))
            ):
                raise VerificationError(f"{archive_path.name} has an invalid member path: {member.name}")
            if member.name in seen:
                raise VerificationError(f"{archive_path.name} repeats {member.name}")
            seen.add(member.name)
            if member.isfile():
                members[relative] = member
        copies = canonical(source)
        for name in members.keys() - copies.keys():
            if name.startswith(("lib/wizzy/std/", "lib/wizzy/skill/")):
                raise VerificationError(f"{archive_path.name}: {name} is absent from the repository copy")
        for name in (*copies, *EXECUTABLES, *TOOLCHAIN):
            if name not in members:
                raise VerificationError(f"{archive_path.name} lacks {name}")
            if not members[name].size:
                raise VerificationError(f"{archive_path.name}: {name} is empty")
        for name, path in copies.items():
            if archive.extractfile(members[name]).read() != path.read_bytes():
                raise VerificationError(f"{archive_path.name}: {name} differs from the repository copy")
        for name in EXECUTABLES:
            if not members[name].mode & stat.S_IXUSR:
                raise VerificationError(f"{archive_path.name}: {name} is not executable by its owner")
            content = archive.extractfile(members[name]).read()
            if RUST_FRONTEND in content:
                raise VerificationError(f"{archive_path.name}: {name} holds the Rust frontend")
            if name == "bin/wzi" and WIZZY_FRONTEND not in content:
                raise VerificationError(f"{archive_path.name}: {name} is not the compiler written in Wizzy")
    return len(copies) + len(EXECUTABLES) + len(TOOLCHAIN)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="verify the required files inside a native release archive")
    parser.add_argument("--archive", type=Path, required=True, help="the final .tar.gz")
    parser.add_argument("--stem", required=True, help="the archive's single top-level directory")
    parser.add_argument(
        "--source", type=Path, default=Path("."), help="the repository root holding the canonical files"
    )
    arguments = parser.parse_args(argv)
    try:
        verified = verify(arguments.archive, arguments.stem, arguments.source)
    except VerificationError as error:
        sys.stderr.write(f"error: {error}\n")
        return 1
    sys.stdout.write(f"verified {verified} members of {arguments.archive.name}\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
