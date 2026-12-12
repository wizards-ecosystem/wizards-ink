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

from seed import digest, extract


ROOT = Path(__file__).resolve().parent.parent
# xz_hash entries from the 1.97.1 rustup channel manifest, dated 2026-07-16.
RUST = {
    "rustc-1.97.1-x86_64-unknown-linux-gnu.tar.xz": "9819d0a32d56bd339585319c80260e332779f5541fd66838ab7e016d6c814819",
    "cargo-1.97.1-x86_64-unknown-linux-gnu.tar.xz": "e1be5f5ff7f7f80ca506fb65770b759edbdc6d303781ed71c5de8ec8a8394779",
    "rust-std-1.97.1-x86_64-unknown-linux-gnu.tar.xz": "1c1e704ae80126b7de34f72ea2825f7fd01736dec20732faed47374b95282fba",
    "rust-std-1.97.1-x86_64-unknown-linux-musl.tar.xz": "51d83178680556f73a5fa8ad865b76a1ff541867445c00fc65dc67246bc2de66",
}


def installer(directory, name, expected):
    path = directory / name
    url = "https://static.rust-lang.org/dist/2026-07-16/" + name
    with urllib.request.urlopen(url, timeout=120) as source, path.open("xb") as destination:
        shutil.copyfileobj(source, destination)
    if digest(path) != expected:
        raise ValueError(f"Rust archive SHA-256 mismatch: {name}")
    return {"path": name, "sha256": expected}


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


def collect(out):
    out = out.resolve()
    if out.exists() or out.is_relative_to(ROOT):
        raise ValueError("choose a new directory outside the checkout")
    out.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=out.parent) as work:
        work = Path(work)
        inputs = work / "inputs"
        inputs.mkdir()
        tree = subprocess.check_output(["git", "rev-parse", "HEAD^{tree}"], cwd=ROOT, text=True).strip()
        source = inputs / "source.tar"
        subprocess.run(["git", "archive", "--format=tar", "--mtime=@0", "-o", source, tree], cwd=ROOT, check=True)
        checkout = work / "checkout"
        extract(source, checkout)
        pin = tomllib.loads((checkout / "rust-toolchain.toml").read_text(encoding="utf-8"))["toolchain"]["channel"]
        if pin != "1.97.1":
            raise ValueError(f"no archive pins for Rust {pin}")
        # Resolve from the archived source, never a mutable worktree's Cargo.lock.
        vendor = work / "vendor"
        subprocess.run(["cargo", "vendor", "--locked", "--versioned-dirs", vendor],
                       cwd=checkout, check=True, stdout=subprocess.DEVNULL)
        dependencies = inputs / "vendor.tar.gz"
        pack_vendor(vendor, dependencies)
        record = {
            "kind": "wizzy-seed-inputs-v1",
            "source": {"path": source.name, "sha256": digest(source)},
            "vendor": {"path": dependencies.name, "sha256": digest(dependencies)},
            "rust": [installer(inputs, name, expected) for name, expected in RUST.items()],
        }
        manifest = inputs / "seed.json"
        manifest.write_text(json.dumps(record, indent=2) + "\n", encoding="utf-8")
        print(f"source tree {tree}, seed.json sha256 {digest(manifest)}")
        inputs.rename(out)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True, help="new directory outside the checkout")
    try:
        collect(parser.parse_args().out)
    except (OSError, ValueError, KeyError, tarfile.TarError, subprocess.CalledProcessError) as error:
        print(f"seed collection failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
