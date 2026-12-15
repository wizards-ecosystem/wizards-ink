"""Collect a candidate's source, locked dependencies and pinned Linux bootstrap tools."""

import argparse
import gzip
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import tomllib
import urllib.request

from bootstrap_artifacts import source_archive
from seed import RUST, RUST_RELEASE, digest, extract


ROOT = Path(__file__).resolve().parent.parent


def installer(directory, name, expected):
    path = directory / name
    url = "https://static.rust-lang.org/dist/2026-07-16/" + name
    with urllib.request.urlopen(url, timeout=120) as source, path.open("xb") as destination:
        shutil.copyfileobj(source, destination)
    if digest(path) != expected:
        raise ValueError(f"Rust archive SHA-256 mismatch: {name}")


def pack_vendor(root, archive):
    """Do not include checkout time, owner, umask or creation order in the archive."""
    with archive.open("xb") as output, gzip.GzipFile(filename="", mode="wb", fileobj=output, mtime=0) as stream:
        with tarfile.open(fileobj=stream, mode="w|") as bundle:
            for path in sorted(root.rglob("*")):
                if path.is_symlink() or not (path.is_dir() or path.is_file()):
                    raise ValueError(f"unexpected dependency entry: {path}")
                if path.is_file():
                    info = tarfile.TarInfo(path.relative_to(root).as_posix())
                    metadata = path.stat()
                    info.mode = 0o755 if metadata.st_mode & 0o111 else 0o644
                    info.size = metadata.st_size
                    with path.open("rb") as source:
                        bundle.addfile(info, source)


def collect(out, revision):
    out = out.resolve()
    if out.exists() or out.is_relative_to(ROOT):
        raise ValueError("choose a new directory outside the checkout")
    out.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=out.parent) as work:
        work = Path(work)
        inputs = work / "inputs"
        inputs.mkdir()
        source = inputs / "source.tar"
        identity = source_archive(source, revision)
        checkout = work / "checkout"
        extract(source, checkout, identity["sha256"])
        pin = tomllib.loads((checkout / "rust-toolchain.toml").read_text(encoding="utf-8"))["toolchain"]["channel"]
        if pin != RUST_RELEASE:
            raise ValueError(f"no archive pins for Rust {pin}")
        # Resolve from the archived source, never a mutable worktree's Cargo.lock.
        vendor = work / "vendor"
        subprocess.run(["cargo", "vendor", "--locked", "--versioned-dirs", vendor],
                       cwd=checkout, check=True, stdout=subprocess.DEVNULL)
        dependencies = inputs / "vendor.tar.gz"
        pack_vendor(vendor, dependencies)
        for name, expected in RUST.items():
            installer(inputs, name, expected)
        record = {
            "kind": "wizzy-seed-inputs-v2",
            "revision": identity["revision"],
            "tree": identity["tree"],
            "source": {"path": source.name, "sha256": identity["sha256"]},
            "vendor": {"path": dependencies.name, "sha256": digest(dependencies)},
            "rust": RUST,
        }
        manifest = inputs / "seed.json"
        manifest.write_text(json.dumps(record, indent=2) + "\n", encoding="utf-8")
        print(f"revision {identity['revision']}, tree {identity['tree']}, seed.json sha256 {digest(manifest)}")
        inputs.rename(out)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True, help="new directory outside the checkout")
    parser.add_argument("--revision", default="HEAD", help="commit or tag to archive (default HEAD)")
    args = parser.parse_args()
    try:
        collect(args.out, args.revision)
    except (OSError, ValueError, KeyError, tarfile.TarError, subprocess.CalledProcessError) as error:
        print(f"seed collection failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
