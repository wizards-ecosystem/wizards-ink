"""Stage a toolchain that `wzi build` links executables with, from this checkout and the pinned Rust toolchain.

    python3 scripts/toolchain.py <root>

<root>/bin/wzi finds the rest beside itself: lib/wizzy/bin/rust-lld (and on Linux the LLVM library it
loads, in lib/wizzy/lib), and lib/wizzy/<target>/ holding libwizbin.a with the C library and start files
the Rust toolchain ships for the host's executable target. The SHA-256 of libwizbin.a is printed for the
build log.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import platform
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
EXE = ".exe" if os.name == "nt" else ""
TARGETS = {
    ("Linux", "x86_64"): "x86_64-unknown-linux-musl",
    ("Windows", "AMD64"): "x86_64-pc-windows-gnu",
}
HOST_TARGETS = {
    "x86_64-unknown-linux-musl": {"x86_64-unknown-linux-gnu", "x86_64-unknown-linux-musl"},
    "x86_64-pc-windows-gnu": {"x86_64-pc-windows-msvc", "x86_64-pc-windows-gnu"},
}


def rustc(*args: str) -> str:
    return subprocess.run(["rustc", *args], cwd=ROOT, check=True, capture_output=True, text=True).stdout


def cargo_build(*args: str, env: dict[str, str] | None = None) -> None:
    subprocess.run(["cargo", "build", "--release", "--locked", *args], cwd=ROOT, check=True, env=env)


def stage(root: Path, binary_target: str | None) -> None:
    if root.exists() or root.is_symlink():
        sys.exit(f"{root} already exists")
    target = TARGETS.get((platform.system(), platform.machine()))
    if target is None:
        sys.exit(f"executables are built on x86-64 Linux and Windows, not on {platform.system()} {platform.machine()}")
    if binary_target is not None and binary_target not in HOST_TARGETS[target]:
        sys.exit(f"{binary_target} cannot run the toolchain for {target}")
    sysroot = Path(rustc("--print", "sysroot").strip())
    host = next(line.split()[1] for line in rustc("-vV").splitlines() if line.startswith("host:"))
    binaries = ["-p", "wzi", "-p", "wizrun"]
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", target], cwd=ROOT
    ))
    cargo_target = Path(metadata["target_directory"])
    registry_roots = set()
    for package in metadata["packages"]:
        if package["source"] != "registry+https://github.com/rust-lang/crates.io-index":
            continue
        directory = Path(package["manifest_path"]).parent
        if directory.name != f'{package["name"]}-{package["version"]}':
            raise ValueError(f"registry sources need versioned directories: {directory}")
        registry_roots.add(directory.parent.resolve())
    binary_directory = cargo_target
    if binary_target is not None:
        binaries.extend(("--target", binary_target))
        binary_directory /= binary_target

    cargo_home = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")).resolve()
    remaps = [f"--remap-path-prefix={ROOT}=.", f"--remap-path-prefix={cargo_home}=cargo"]
    remaps.extend(f"--remap-path-prefix={path}=cargo-registry" for path in sorted(registry_roots))
    remap = "\x1f".join(remaps)
    cargo_build("-p", "wizbin", "--target", target, env={**os.environ, "CARGO_ENCODED_RUSTFLAGS": remap})
    cargo_build(*binaries)

    root.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=f".{root.name}-", dir=root.parent) as temporary:
        stage_root = Path(temporary) / root.name
        wizzy = stage_root / "lib" / "wizzy"
        files = wizzy / target
        for directory in (stage_root / "bin", wizzy / "bin", wizzy / "lib", files):
            directory.mkdir(parents=True)
        for binary in (f"wzi{EXE}", f"wizrun{EXE}"):
            shutil.copy2(binary_directory / "release" / binary, stage_root / "bin")
        rustlib = sysroot / "lib" / "rustlib"
        shutil.copy2(rustlib / host / "bin" / f"rust-lld{EXE}", wizzy / "bin")
        for notice in ("COPYRIGHT.html", "COPYRIGHT-library.html"):
            shutil.copy2(sysroot / "share" / "doc" / "rust" / notice, wizzy)
        for library in (sysroot / "lib").glob("libLLVM*"):
            shutil.copy2(library, wizzy / "lib")
        for library in (sysroot / "bin").glob("libLLVM*.dll"):
            shutil.copy2(library, wizzy / "bin")
        target_lib = Path(rustc("--print", "target-libdir", "--target", target).strip())
        for item in (target_lib / "self-contained").iterdir():
            shutil.copy2(item, files)
        if target.endswith("windows-gnu"):
            for start in ("rsbegin.o", "rsend.o"):
                shutil.copy2(target_lib / start, files)
        archive = files / "libwizbin.a"
        shutil.copy2(cargo_target / target / "release" / "libwizbin.a", archive)
        with archive.open("rb") as data:
            digest = hashlib.file_digest(data, "sha256").hexdigest()
        stage_root.rename(root)
    print(f"libwizbin.a {target} sha256 {digest}")
    print(f"staged {root}")


def main() -> None:
    parser = argparse.ArgumentParser(description="Stage a toolchain that `wzi build` links executables with.")
    parser.add_argument("root", type=Path)
    parser.add_argument("--target", help="Cargo target for the host binaries")
    args = parser.parse_args()
    stage(args.root.absolute(), args.target)


if __name__ == "__main__":
    main()
