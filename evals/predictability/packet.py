"""Prepare a source-only predictability packet from immutable Git blobs."""

import argparse
import hashlib
import io
import re
import subprocess
import sys
import zipfile
from pathlib import Path

ROOT = "evals/predictability"
NAMES = (
    "roster", "reserve", "cart", "window", "retry", "lease", "snapshot", "crates",
    "backlog", "failover", "mirrors", "teardown", "batches", "renders", "spinner", "postings",
)


def git(*args):
    return subprocess.check_output(["git", "--no-replace-objects", *args])


def packet(revision, reader, sitting):
    if not re.fullmatch(r"[0-9a-f]{40}", revision) or git("cat-file", "-t", revision) != b"commit\n":
        raise ValueError("provide the full Git commit SHA, not a ref, tag or tree")
    start = (int(reader[1:]) - 1) * 2 + (sitting - 1) * 8
    members = {f"{ROOT}/reader-sheet.md": "reader-sheet.md"}
    for offset in range(8):
        number = (start + offset) % 16
        filename = f"s{number + 1:02}_{NAMES[number]}.wzi"
        members[f"{ROOT}/snippets/{filename}"] = f"{offset + 1:02}/{filename}"

    blobs = {}
    for entry in git("ls-tree", "-z", "--full-tree", revision, "--", *members).split(b"\0"):
        if entry:
            meta, path = entry.decode("ascii").split("\t")
            mode, kind, oid = meta.split()
            if mode != "100644" or kind != "blob":
                raise ValueError(f"expected a regular study file: {path}")
            blobs[path] = oid
    if blobs.keys() != members.keys():
        raise ValueError("missing frozen study material at this revision")
    data = io.BytesIO()
    with zipfile.ZipFile(data, "w") as bundle:
        for path, member in members.items():
            info = zipfile.ZipInfo(member)
            info.create_system = 3
            info.external_attr = 0o100644 << 16
            bundle.writestr(info, git("cat-file", "blob", blobs[path]))
    return data.getvalue()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("revision", help="full, frozen study commit")
    parser.add_argument("reader", choices=[f"R{n}" for n in range(1, 7)])
    parser.add_argument("sitting", type=int, choices=(1, 2))
    parser.add_argument("output", type=Path, help="new ZIP path, outside the reader workspace")
    args = parser.parse_args()
    try:
        data = packet(args.revision, args.reader, args.sitting)
        with args.output.open("xb") as handle:
            handle.write(data)
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"{error}\n")
    print(args.revision, args.reader, args.sitting, hashlib.sha256(data).hexdigest())


if __name__ == "__main__":
    sys.exit(main())
