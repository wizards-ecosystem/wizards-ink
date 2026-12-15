"""Materialize verified source inputs and replay the bootstrap with Cargo offline.

Provision the host C toolchain and a musl C compiler before isolating the network.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import tomllib

from bootstrap_artifacts import read_manifest


RUST_RELEASE = "1.97.1"
# xz_hash entries from the 1.97.1 rustup channel manifest, dated 2026-07-16.
RUST = {
    "rustc-1.97.1-x86_64-unknown-linux-gnu.tar.xz": "9819d0a32d56bd339585319c80260e332779f5541fd66838ab7e016d6c814819",
    "cargo-1.97.1-x86_64-unknown-linux-gnu.tar.xz": "e1be5f5ff7f7f80ca506fb65770b759edbdc6d303781ed71c5de8ec8a8394779",
    "rust-std-1.97.1-x86_64-unknown-linux-gnu.tar.xz": "1c1e704ae80126b7de34f72ea2825f7fd01736dec20732faed47374b95282fba",
    "rust-std-1.97.1-x86_64-unknown-linux-musl.tar.xz": "51d83178680556f73a5fa8ad865b76a1ff541867445c00fc65dc67246bc2de66",
}


def digest(path: Path) -> str:
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def archive(entry: object, base: Path) -> Path:
    if not isinstance(entry, dict) or set(entry) != {"path", "sha256"}:
        raise ValueError("each archive needs only path and sha256")
    name, expected = entry["path"], entry["sha256"]
    if not isinstance(name, str) or not name or not isinstance(expected, str) or not re.fullmatch(r"[0-9a-f]{64}", expected):
        raise ValueError("invalid archive path or SHA-256")
    if Path(name).name != name:
        raise ValueError(f"expected an archive beside the manifest: {name}")
    path = base / name
    if path.is_symlink() or not path.is_file() or digest(path) != expected:
        raise ValueError(f"archive SHA-256 mismatch: {path}")
    return path


def extract(path: Path, destination: Path) -> None:
    destination.mkdir()
    with tarfile.open(path, "r:*") as bundle:
        seen = set()
        for member in bundle:
            parts = Path(member.name).parts
            if (not parts or member.name.startswith("/") or ".." in parts
                    or not (member.isfile() or member.isdir() or member.issym() or member.islnk())):
                raise ValueError(f"unsupported archive member: {member.name}")
            if member.isfile() and member.name in seen:
                raise ValueError(f"duplicate archive member: {member.name}")
            seen.add(member.name)
            bundle.extract(member, destination, filter="data")


def inputs(manifest_path: Path, reference: Path) -> tuple[Path, Path, list[Path]]:
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    fields = {"kind", "revision", "tree", "source", "vendor", "rust"}
    if not isinstance(manifest, dict) or set(manifest) != fields or manifest["kind"] != "wizzy-seed-inputs-v2":
        raise ValueError("invalid seed inputs manifest")
    if manifest["rust"] != RUST:
        raise ValueError("the Rust installers differ from the pinned toolchain")
    for key in ("revision", "tree"):
        if not isinstance(manifest[key], str) or not re.fullmatch(r"[0-9a-f]{40}", manifest[key]):
            raise ValueError(f"invalid Git {key}")
    base = manifest_path.parent
    source = archive(manifest["source"], base)
    expected = {
        "revision": manifest["revision"], "tree": manifest["tree"],
        "sha256": manifest["source"]["sha256"], "dirty": False,
    }
    if read_manifest(reference).get("source") != expected:
        raise ValueError("seed source differs from the clean bootstrap reference")
    vendor = archive(manifest["vendor"], base)
    rust = [archive({"path": name, "sha256": sha}, base) for name, sha in RUST.items()]
    return source, vendor, rust


def configure_cargo(home: Path, vendor: Path) -> None:
    (home / "config.toml").write_text(
        '[source.crates-io]\nreplace-with = "vendored-sources"\n'
        '[source.vendored-sources]\ndirectory = ' + json.dumps(str(vendor)) + '\n'
        '[net]\noffline = true\n', encoding="utf-8")


def replay(manifest_path: Path, out: Path, reference: Path) -> None:
    manifest_path = manifest_path.resolve(strict=True)
    reference = reference.resolve(strict=True)
    manifest_digest, reference_digest = digest(manifest_path), digest(reference)
    source, vendor, rust = inputs(manifest_path, reference)
    out = out.absolute()
    if out.exists() or out.is_symlink():
        raise ValueError(f"output already exists: {out}")
    out.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=f".{out.name}-", dir=out.parent) as temporary:
        root = Path(temporary) / "replay"
        root.mkdir()
        extract(source, root / "source")
        pin = tomllib.loads((root / "source" / "rust-toolchain.toml").read_text(encoding="utf-8"))["toolchain"]["channel"]
        if pin != RUST_RELEASE:
            raise ValueError(f"no archive pins for Rust {pin}")
        extract(vendor, root / "vendor")
        prefix = root / "rust"
        for index, component in enumerate(rust):
            unpack = root / f"component-{index}"
            extract(component, unpack)
            entries = list(unpack.iterdir())
            if len(entries) != 1 or not entries[0].is_dir() or not (entries[0] / "install.sh").is_file():
                raise ValueError(f"expected one Rust component installer: {component}")
            subprocess.run(["sh", str(entries[0] / "install.sh"), f"--prefix={prefix}", "--disable-ldconfig"], check=True)
            shutil.rmtree(unpack)
        cargo_home = root / "cargo-home"
        cargo_home.mkdir()
        configure_cargo(cargo_home, root / "vendor")
        env = {k: v for k, v in os.environ.items() if not k.startswith(("CARGO_", "RUST"))}
        env.update({"PATH": str(prefix / "bin") + os.pathsep + env.get("PATH", ""),
                    "CARGO_HOME": str(cargo_home), "CARGO_NET_OFFLINE": "true"})
        version = subprocess.check_output([str(prefix / "bin" / "rustc"), "-vV"], text=True, env=env)
        releases = [line.removeprefix("release: ") for line in version.splitlines() if line.startswith("release: ")]
        if releases != [pin]:
            raise ValueError(f"installed rustc release {releases} does not match pin {pin}")
        if not (prefix / "bin" / "cargo").is_file():
            raise ValueError("Rust archives did not install cargo")
        subprocess.run([sys.executable, "scripts/verify.py", "bootstrap", "--out", str(root / "bootstrap"),
                        "--against", str(reference)], cwd=root / "source", env=env, check=True)
        if (manifest_digest, reference_digest) != (digest(manifest_path), digest(reference)):
            raise ValueError("the seed or reference manifest changed during replay")
        receipt = {
            "kind": "wizzy-seed-replay-v1",
            "source": read_manifest(reference)["source"],
            "seed_sha256": manifest_digest,
            "reference_sha256": reference_digest,
            "bootstrap_sha256": digest(root / "bootstrap" / "manifest.json"),
        }
        (root / "replay.json").write_text(json.dumps(receipt, indent=2) + "\n", encoding="utf-8")
        configure_cargo(cargo_home, out / "vendor")
        root.rename(out)
    print(f"offline bootstrap replay: {out}")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--manifest", type=Path, required=True, help="trusted archive paths and SHA-256 values")
    parser.add_argument("--against", type=Path, required=True, help="trusted bootstrap artifact manifest")
    parser.add_argument("--out", type=Path, required=True, help="new replay directory")
    args = parser.parse_args()
    try:
        replay(args.manifest, args.out, args.against)
    except (OSError, ValueError, KeyError, tarfile.TarError, subprocess.CalledProcessError) as error:
        print(f"seed replay failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
