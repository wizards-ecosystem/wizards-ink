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


def digest(path: Path) -> str:
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def archive(entry: object, base: Path) -> Path:
    if not isinstance(entry, dict) or set(entry) != {"path", "sha256"}:
        raise ValueError("each archive needs only path and sha256")
    name, expected = entry["path"], entry["sha256"]
    if not isinstance(name, str) or not name or not isinstance(expected, str) or not re.fullmatch(r"[0-9a-f]{64}", expected):
        raise ValueError("invalid archive path or SHA-256")
    path = (base / name).resolve(strict=True)
    if not path.is_file() or digest(path) != expected:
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


def replay(manifest_path: Path, out: Path, reference: Path) -> None:
    manifest_path = manifest_path.resolve(strict=True)
    reference = reference.resolve(strict=True)
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    if not isinstance(manifest, dict) or set(manifest) != {"kind", "source", "vendor", "rust"} or manifest["kind"] != "wizzy-seed-inputs-v1":
        raise ValueError("invalid seed inputs manifest")
    if not isinstance(manifest["rust"], list) or not manifest["rust"]:
        raise ValueError("rust must be a nonempty list of component archives")
    source = archive(manifest["source"], manifest_path.parent)
    vendor = archive(manifest["vendor"], manifest_path.parent)
    rust = [archive(item, manifest_path.parent) for item in manifest["rust"]]
    out = out.absolute()
    if out.exists() or out.is_symlink():
        raise ValueError(f"output already exists: {out}")
    out.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=f".{out.name}-", dir=out.parent) as temporary:
        root = Path(temporary) / "replay"
        root.mkdir()
        extract(source, root / "source")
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
        (cargo_home / "config.toml").write_text(
            '[source.crates-io]\nreplace-with = "vendored-sources"\n'
            '[source.vendored-sources]\ndirectory = ' + json.dumps(str(root / "vendor")) + '\n'
            '[net]\noffline = true\n', encoding="utf-8")
        env = {k: v for k, v in os.environ.items() if not k.startswith(("CARGO_", "RUST"))}
        env.update({"PATH": str(prefix / "bin") + os.pathsep + env.get("PATH", ""),
                    "CARGO_HOME": str(cargo_home), "CARGO_NET_OFFLINE": "true"})
        pin = tomllib.loads((root / "source" / "rust-toolchain.toml").read_text(encoding="utf-8"))["toolchain"]["channel"]
        version = subprocess.check_output([str(prefix / "bin" / "rustc"), "-vV"], text=True, env=env)
        releases = [line.removeprefix("release: ") for line in version.splitlines() if line.startswith("release: ")]
        if releases != [pin]:
            raise ValueError(f"installed rustc release {releases} does not match pin {pin}")
        if not (prefix / "bin" / "cargo").is_file():
            raise ValueError("Rust archives did not install cargo")
        subprocess.run([sys.executable, "scripts/verify.py", "bootstrap", "--out", str(root / "bootstrap"),
                        "--against", str(reference)], cwd=root / "source", env=env, check=True)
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
