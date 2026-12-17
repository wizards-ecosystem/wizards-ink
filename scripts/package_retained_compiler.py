#!/usr/bin/env python3
"""Package a retained Wizzy compiler for a private Linux musl rehearsal."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
from os.path import samestat
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import tomllib
from typing import BinaryIO

from agent_rehearsal_evidence import unique_object
from bootstrap_artifacts import fingerprint, link_inputs, standard_fingerprint, tree_fingerprint, verify_checkout, verify_products
from package_release import package
from rehearse_install import rehearse
from release_artifacts import checksums, workflow_identity
from release_version import parse_version
from toolchain import ROOT, RUNTIME_ARCHIVES
from verify_release_archive import REQUIRED, VerificationError, verify
from verify_release_compiler import TARGET, checked_archive, record, replay_records, stage_b, verify_archive


MAX_ARCHIVE_BYTES = 2 << 30


def unpack_substrate(bundle: Path, identity: str, repository: str, commit: str, version: str,
                     levels: list[str], stem: str, scratch: Path) -> Path:
    provenance = (bundle / "candidate-build.json").read_bytes()
    if hashlib.sha256(provenance).hexdigest() != identity:
        raise ValueError("the substrate provenance differs from the approved workflow record")
    workflow = json.loads(provenance, object_pairs_hook=unique_object)
    workflow_identity(workflow, version, commit, levels, repository)
    dist = bundle / "dist"
    sums = (dist / "SHA256SUMS").read_bytes()
    if hashlib.sha256(sums).hexdigest() != workflow.get("checksumsSha256"):
        raise ValueError("the substrate checksum list differs from the approved workflow record")
    snapshot = scratch / "SHA256SUMS"
    snapshot.write_bytes(sums)
    name = f"{stem}.tar.gz"
    expected = checksums(snapshot, version).get(name)
    with tempfile.TemporaryFile(dir=scratch) as verified, (dist / name).open("rb") as original:
        copied = 0
        digest = hashlib.sha256()
        while chunk := original.read(1 << 20):
            copied += len(chunk)
            if copied > MAX_ARCHIVE_BYTES:
                raise ValueError("the substrate archive exceeds the private packaging limit")
            digest.update(chunk)
            verified.write(chunk)
        if expected != digest.hexdigest():
            raise ValueError("the substrate archive differs from the approved workflow archive")
        verified.seek(0)
        with checked_archive(verified, stem) as (archive, members):
            archive.extractall(scratch, members.values(), filter="data")
    return scratch / stem


def check_toolchain(stage: Path, artifacts: dict, version: str) -> None:
    library = stage / "lib" / "wizzy"
    for path, entries in (
        (stage, {"bin", "lib", *REQUIRED}),
        (stage / "bin", {"wzi", "wizfiles", "wizrun"}),
        (stage / "lib", {"wizzy"}),
        (library, {"bin", "lib", "std", "skill", "toolchain.toml", "COPYRIGHT.html",
                   "COPYRIGHT-library.html", TARGET}),
    ):
        if {member.name for member in path.iterdir()} != entries:
            raise ValueError(f"unexpected retained toolchain contents: {path.relative_to(stage)}")
    toolchain_id = tomllib.loads((library / "toolchain.toml").read_text(encoding="utf-8"))
    if (toolchain_id["release"], toolchain_id["target"]) != (version, "linux"):
        raise ValueError("the retained toolchain has a different release or platform")
    if standard_fingerprint(stage) != artifacts["toolchain"]:
        raise ValueError("the staged standard library or metadata differs from the retained compiler inputs")
    if tree_fingerprint(library / "skill") != tree_fingerprint(ROOT / "crates" / "wzi" / "skill"):
        raise ValueError("the staged skill differs from the release source")
    for name in REQUIRED:
        found = stage / name
        if name == "third-party-notices.txt":
            if not found.stat().st_size:
                raise ValueError("the approved substrate lacks release notices")
        elif found.read_bytes() != (ROOT / name).read_bytes():
            raise ValueError(f"the substrate {name} differs from the release source")
    link_names = {"target", "rust-lld", "linker-bin", "linker-libraries", *RUNTIME_ARCHIVES.values()}
    expected_runtime = {name: value for name, value in artifacts.items()
                        if name in link_names or name.startswith("link/")}
    if link_inputs(stage) != expected_runtime:
        raise ValueError("the substrate runtime or linker differs from the retained compiler inputs")
    required = [
        stage / "bin" / "wzi",
        stage / "bin" / "wizrun",
        stage / "bin" / "wizfiles",
        library / "bin" / "wizhost",
        library / "bin" / "rust-lld",
        library / "COPYRIGHT.html",
        library / "COPYRIGHT-library.html",
        *(library / TARGET / archive for archive in RUNTIME_ARCHIVES.values()),
    ]
    if any(not path.is_file() or path.stat().st_size == 0 for path in required):
        raise ValueError("the retained toolchain lacks a required host, runtime, or notice")


def archive_digest(stream: BinaryIO) -> str:
    stream.seek(0)
    return hashlib.file_digest(stream, "sha256").hexdigest()


def build_archive(commit: str, version: str, reference: Path, seed: Path, replay: Path,
                  replay_receipt_sha256: str, bundle: Path, provenance_sha256: str,
                  repository: str, output: Path, *, rehearse_install: bool = False) -> tuple[Path, str]:
    parse_version(version)
    stem = f"wzi-{version}-{TARGET}"
    if output.name != f"{stem}.tar.gz":
        raise ValueError(f"expected an output named {stem}.tar.gz")
    directory = output.parent.resolve(strict=True)
    reference = reference.resolve(strict=True)
    replay = replay.resolve(strict=True)
    bundle = bundle.resolve(strict=True)
    if any(directory.is_relative_to(root) for root in (ROOT, reference, replay, bundle)):
        raise ValueError("write the archive outside the source and retained evidence")
    output = directory / output.name
    if output.exists() or output.is_symlink():
        raise ValueError(f"output already exists: {output}")
    if reference.samefile(replay / "bootstrap"):
        raise ValueError("the reference and replay bootstrap must be separate")
    if not re.fullmatch(r"[0-9a-f]{64}", provenance_sha256):
        raise ValueError("expected the trusted SHA-256 of the substrate workflow record")

    inputs = replay_records(reference / "manifest.json", seed, replay / "replay.json", replay_receipt_sha256,
                            replay / "reference.json", replay / "bootstrap" / "manifest.json")
    verified = record(inputs[0], "wizzy-bootstrap-v1")
    source, artifacts = verified["source"], verified["artifacts"]
    if not isinstance(source, dict) or source["revision"] != commit:
        raise ValueError("the retained reference differs from the release checkout")
    expected = stage_b(commit, source["tree"], *inputs)
    verify_checkout(source, artifacts)
    verify_products(reference, verified)
    lock = tomllib.loads((ROOT / "Cargo.lock").read_text(encoding="utf-8"))
    if {pkg["version"] for pkg in lock["package"] if pkg["name"] == "wzi"} != {version}:
        raise ValueError("the archive version differs from the locked compiler version")
    compiler = reference / "builds" / "first" / "B"
    if compiler.is_symlink() or not compiler.is_file():
        raise ValueError("expected a retained Stage B executable file")

    recorded = reference / "builds" / "first" / "toolchain" / "lib" / "wizzy"
    levels = tomllib.loads((recorded / "toolchain.toml").read_text(encoding="utf-8"))["levels"]
    with tempfile.TemporaryDirectory(prefix=f".{stem}-", dir=directory) as scratch:
        scratch = Path(scratch)
        stage = unpack_substrate(bundle, provenance_sha256, repository, commit, version, levels, stem, scratch)
        check_toolchain(stage, artifacts, version)
        installed = stage / "bin" / "wzi"
        stage_zero = fingerprint(installed)
        if (stage_zero["bytes"], stage_zero["sha256"]) == expected:
            raise ValueError("the substrate already contains Stage B")
        shutil.copyfile(compiler, installed)
        installed.chmod(0o755)
        identity = fingerprint(installed)
        if (identity["bytes"], identity["sha256"]) != expected:
            raise ValueError("the staged compiler differs from the verified Stage B")

        archive = scratch / output.name
        package(stage, archive, "tar.gz")
        verify(archive, stem, stage, ("bin/wzi", "bin/wizrun"))
        with archive.open("rb") as stream:
            verify_archive(stream, stem, expected)
            checksum = archive_digest(stream)
            if rehearse_install:
                stream.seek(0)
                extracted = scratch / "installed"
                with checked_archive(stream, stem) as (tar, members):
                    tar.extractall(extracted, members.values(), filter="data")
                rehearse(extracted / stem)
            verify_checkout(source, artifacts)
            if rehearse_install and (
                not samestat(os.fstat(stream.fileno()), archive.lstat()) or archive_digest(stream) != checksum
            ):
                raise ValueError("release archive changed during the install rehearsal")
            os.fchmod(stream.fileno(), 0o600)
            os.link(archive, output, follow_symlinks=False)
    return output, checksum


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--commit", required=True, help="the trusted release source commit")
    parser.add_argument("--version", required=True)
    parser.add_argument("--reference", required=True, type=Path, help="the trusted retained bootstrap directory")
    parser.add_argument("--seed", required=True, type=Path, help="the frozen seed manifest")
    parser.add_argument("--replay", required=True, type=Path, help="the independently isolated replay directory")
    parser.add_argument("--replay-receipt-sha256", required=True, help="independently retained digest of replay.json")
    parser.add_argument("--bundle", required=True, type=Path, help="the approved same-commit Stage 0 workflow bundle")
    parser.add_argument("--provenance-sha256", required=True, help="trusted digest of the bundle candidate-build.json")
    parser.add_argument("--repository", required=True, help="owner/repo from trusted release metadata")
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--rehearse-install", action="store_true",
                        help="on Linux x86-64, run the extracted Stage B first project before writing the output")
    args = parser.parse_args(argv)
    try:
        archive, checksum = build_archive(args.commit, args.version, args.reference, args.seed,
                                          args.replay, args.replay_receipt_sha256, args.bundle,
                                          args.provenance_sha256, args.repository,
                                          args.output, rehearse_install=args.rehearse_install)
    except (OSError, ValueError, KeyError, TypeError, EOFError, tarfile.TarError, VerificationError, subprocess.CalledProcessError) as error:
        print(f"retained compiler packaging failed: {error}", file=sys.stderr)
        return 1
    print(f"{checksum}  {archive.name}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
