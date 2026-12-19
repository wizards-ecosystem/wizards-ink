#!/usr/bin/env python3
"""Match the packaged native compiler to an already-qualified fixed point.

Trust in the reference and proof of an isolated replay belong to the release gate.
"""

from __future__ import annotations

import argparse
from contextlib import contextmanager
import gzip
import hashlib
import json
from pathlib import Path
import re
import sys
import tarfile
from typing import BinaryIO

from agent_rehearsal_evidence import unique_object
from seed import RUST, manifest_bytes


TARGET = "x86_64-unknown-linux-musl"
MAX_TAR_BYTES = 8 << 30
MAX_MEMBERS = 4096
EXECUTABLES = ("bin/wzi", "bin/wizrun", "bin/wizfiles", "lib/wizzy/bin/wizhost", "lib/wizzy/bin/rust-lld")
BOOTSTRAP_FIELDS = {"kind", "source", "artifacts", "host", "host_tools", "image_host"}


def record(data: bytes, kind: str) -> dict:
    value = json.loads(data, object_pairs_hook=unique_object)
    if not isinstance(value, dict) or value.get("kind") != kind:
        raise ValueError(f"expected a {kind} record")
    return value


def fingerprint(value: dict) -> tuple[int, str]:
    if type(value["bytes"]) is not int or value["bytes"] <= 0:
        raise ValueError("invalid bootstrap artifact size")
    if not re.fullmatch(r"[0-9a-f]{64}", value["sha256"]):
        raise ValueError("invalid bootstrap artifact SHA-256")
    return value["bytes"], value["sha256"]


def stage_b(commit: str, tree: str, reference: bytes, seed: bytes,
            receipt: bytes, rebuilt: bytes) -> tuple[int, str]:
    if not all(re.fullmatch(r"[0-9a-f]{40}", value) for value in (commit, tree)):
        raise ValueError("expected full release commit and tree SHAs")
    bootstrap = record(reference, "wizzy-bootstrap-v1")
    frozen = record(seed, "wizzy-seed-inputs-v2")
    if set(frozen) != {"kind", "revision", "tree", "source", "vendor", "rust"}:
        raise ValueError("invalid frozen seed manifest fields")
    if frozen["rust"] != RUST:
        raise ValueError("the seed Rust installers differ from the recorded toolchain")
    replay = record(receipt, "wizzy-seed-replay-v2")
    if replay.get("hops") != []:
        raise ValueError("only a root seed replay without successor hops can be packaged")
    replayed = record(rebuilt, "wizzy-bootstrap-v1")
    if set(bootstrap) != BOOTSTRAP_FIELDS or set(replayed) != BOOTSTRAP_FIELDS:
        raise ValueError("invalid bootstrap manifest fields")
    if replayed["source"] is not None:
        raise ValueError("expected a replay rebuilt from the archived source")
    source_hash = frozen["source"]["sha256"]
    if not re.fullmatch(r"[0-9a-f]{64}", source_hash):
        raise ValueError("invalid frozen source SHA-256")
    source = {"revision": commit, "tree": tree, "sha256": source_hash, "dirty": False}
    if (frozen["revision"], frozen["tree"]) != (commit, tree):
        raise ValueError("frozen seed differs from release commit or tree")
    if bootstrap["source"] != source or bootstrap["source"]["dirty"] is not False:
        raise ValueError("reference differs from the clean release source")
    expected_receipt = {
        "kind": "wizzy-seed-replay-v2", "source": source, "hops": [],
        "seed_sha256": hashlib.sha256(seed).hexdigest(),
        "reference_sha256": hashlib.sha256(reference).hexdigest(),
        "bootstrap_sha256": hashlib.sha256(rebuilt).hexdigest(),
    }
    if replay != expected_receipt or replay["source"]["dirty"] is not False:
        raise ValueError("replay receipt does not bind the supplied evidence")
    artifacts = bootstrap["artifacts"]
    if artifacts["target"] != TARGET:
        raise ValueError(f"reference is not for {TARGET}")
    if replayed["artifacts"] != artifacts:
        raise ValueError("replay artifact digests differ from the reference")
    for left, right in (("first/A", "second/A"), ("B", "C"), ("B.wzm", "C.wzm")):
        if left not in artifacts or right not in artifacts:
            raise ValueError(f"missing bootstrap artifact pair: {left} and {right}")
        if fingerprint(artifacts[left]) != fingerprint(artifacts[right]):
            raise ValueError(f"bootstrap artifacts disagree: {left} and {right}")
    compiler = fingerprint(artifacts["B"])
    if compiler == fingerprint(bootstrap["host"]):
        raise ValueError("reference does not distinguish stage B from stage 0")
    return compiler


def replay_records(reference: Path, seed: Path, receipt: Path, receipt_sha256: str,
                   replay_reference: Path, rebuilt: Path) -> tuple[bytes, bytes, bytes, bytes]:
    receipt_bytes, _ = manifest_bytes(receipt, receipt_sha256)
    reference_bytes = reference.read_bytes()
    if reference_bytes != replay_reference.read_bytes():
        raise ValueError("the isolated replay retained a different bootstrap reference")
    return reference_bytes, seed.read_bytes(), receipt_bytes, rebuilt.read_bytes()


@contextmanager
def checked_archive(stream: BinaryIO, stem: str):
    if not re.fullmatch(rf"wzi-[0-9][A-Za-z0-9.+-]*-{TARGET}", stem):
        raise ValueError(f"expected a release archive stem for {TARGET}")
    with gzip.GzipFile(fileobj=stream) as uncompressed, tarfile.open(fileobj=uncompressed, mode="r:") as archive:
        members = {}
        for member in archive:
            parts = member.name.split("/")
            if (parts[0] != stem or any(part in ("", ".", "..") for part in parts)
                    or member.name in members or member.type not in (tarfile.DIRTYPE, tarfile.REGTYPE)
                    or member.offset_data != member.offset + tarfile.BLOCKSIZE or member.pax_headers
                    or archive.offset > MAX_TAR_BYTES or len(members) >= MAX_MEMBERS):
                raise ValueError(f"unsupported release archive member: {member.name}")
            members[member.name] = member
        tail = 2 * tarfile.BLOCKSIZE
        tail += -(archive.offset + tail) % tarfile.RECORDSIZE
        uncompressed.seek(archive.offset)
        if uncompressed.read(tail + 1) != bytes(tail):
            raise ValueError("unexpected trailing data or incomplete release archive")
        yield archive, members


def verify_archive(stream: BinaryIO, stem: str, expected: tuple[int, str]) -> str:
    compiler = f"{stem}/bin/wzi"
    with checked_archive(stream, stem) as (archive, members):
        for relative in EXECUTABLES:
            name = f"{stem}/{relative}"
            entry = members.get(name)
            if entry is None:
                raise ValueError(f"release archive lacks {name}")
            if not entry.isfile() or entry.mode != 0o755:
                raise ValueError(f"release archive member is not executable: {name}")
            if entry.size == 0:
                raise ValueError(f"release archive executable is empty: {name}")
        member = members[compiler]
        with archive.extractfile(member) as executable:
            actual = member.size, hashlib.file_digest(executable, "sha256").hexdigest()
        if actual != expected:
            raise ValueError(f"{compiler} differs from recorded stage B")
    return compiler

def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--archive", required=True, type=Path)
    parser.add_argument("--stem", required=True)
    parser.add_argument("--commit", required=True, help="the release source commit")
    parser.add_argument("--tree", required=True, help="the release source tree")
    parser.add_argument("--reference", required=True, type=Path, help="trusted bootstrap manifest")
    parser.add_argument("--seed", required=True, type=Path, help="frozen seed manifest")
    parser.add_argument("--replay-receipt", required=True, type=Path, help="isolated replay.json")
    parser.add_argument("--replay-receipt-sha256", required=True, help="independently retained digest of replay.json")
    parser.add_argument("--replay-reference", required=True, type=Path, help="the isolated replay's reference.json")
    parser.add_argument("--replayed-bootstrap", required=True, type=Path, help="replayed manifest")
    args = parser.parse_args(argv)
    try:
        inputs = replay_records(args.reference, args.seed, args.replay_receipt, args.replay_receipt_sha256,
                                args.replay_reference, args.replayed_bootstrap)
        expected = stage_b(args.commit, args.tree, *inputs)
        with args.archive.open("rb") as stream:
            compiler = verify_archive(stream, args.stem, expected)
    except (OSError, ValueError, KeyError, TypeError, EOFError, tarfile.TarError) as error:
        print(f"release compiler check failed: {error}", file=sys.stderr)
        return 1
    print(f"{compiler} matches stage B at {args.commit} ({expected[1]})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
