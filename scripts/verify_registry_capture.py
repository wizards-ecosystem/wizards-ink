#!/usr/bin/env python3
"""Compare a retained publish archive with a complete crates.io sparse-index 200 body.

Reads the captured body from stdin. Supply the status of that same response.
This checks the four receipt fields, not registry origin, freshness, complete
transport, or archive custody. A non-match is never permission to publish.
"""
import argparse
import hashlib
import json
import re
import sys
from pathlib import Path

NUMBER = r"(?:0|[1-9][0-9]*)"
PRE = r"(?:0|[1-9][0-9]*|[0-9]*[A-Za-z-][0-9A-Za-z-]*)"
VERSION = re.compile(rf"{NUMBER}\.{NUMBER}\.{NUMBER}(?:-{PRE}(?:\.{PRE})*)?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?")


def unique_fields(pairs):
    result = dict(pairs)
    if len(result) != len(pairs):
        raise ValueError("duplicate JSON field")
    return result


def invalid_constant(value):
    raise ValueError(f"invalid JSON constant: {value}")


def compare(args, stream):
    if args.status != 200:
        raise ValueError(f"expected a complete 200 index capture, got {args.status}")
    if not re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_-]*", args.package) or not VERSION.fullmatch(args.version):
        raise ValueError("invalid requested name or version")
    with args.archive.open("rb") as archive:
        digest = hashlib.sha256()
        size = 0
        while block := archive.read(1 << 20):
            size += len(block)
            digest.update(block)
        if not size:
            raise ValueError("empty archive")
    seen = set()
    target = None
    for raw in stream:
        row = json.loads(raw.decode("utf-8"), object_pairs_hook=unique_fields, parse_constant=invalid_constant)
        if not isinstance(row, dict) or row.get("name") != args.package:
            raise ValueError("unexpected package in index")
        version, checksum, yanked = (row.get(k) for k in ("vers", "cksum", "yanked"))
        if not isinstance(version, str) or not VERSION.fullmatch(version) or version in seen:
            raise ValueError("invalid or duplicate version")
        if not isinstance(checksum, str) or not re.fullmatch(r"[0-9a-f]{64}", checksum) or type(yanked) is not bool:
            raise ValueError("invalid checksum or yanked flag")
        seen.add(version)
        if version == args.version:
            target = (checksum, yanked)
    if not seen:
        raise ValueError("empty index capture")
    if target is None:
        return 1, "not listed in capture"
    if target != (digest.hexdigest(), False):
        return 3, "conflict: checksum mismatch or version yanked"
    return 0, f"matched {args.package} {args.version} sha256:{digest.hexdigest()}"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("package")
    parser.add_argument("version")
    parser.add_argument("archive", type=Path)
    parser.add_argument("--status", type=int, required=True)
    try:
        code, message = compare(parser.parse_args(), sys.stdin.buffer)
    except (OSError, ValueError, RecursionError) as exc:
        code, message = 2, f"unresolved: {exc}"
    print(message, file=sys.stderr if code else sys.stdout)
    return code


if __name__ == "__main__":
    sys.exit(main())
