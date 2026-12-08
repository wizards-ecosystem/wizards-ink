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
import os
import platform
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
EXE = ".exe" if os.name == "nt" else ""
TARGETS = {
    ("Linux", "x86_64"): "x86_64-unknown-linux-musl",
    ("Windows", "AMD64"): "x86_64-pc-windows-gnu",
}


def rustc(*args: str) -> str:
    return subprocess.run(["rustc", *args], cwd=ROOT, check=True, capture_output=True, text=True).stdout


def cargo_build(*args: str, env: dict[str, str] | None = None) -> None:
    subprocess.run(["cargo", "build", "--release", "--locked", *args], cwd=ROOT, check=True, env=env)


def stage(root: Path) -> None:
    target = TARGETS.get((platform.system(), platform.machine()))
    if target is None:
        sys.exit(f"executables are built on x86-64 Linux and Windows, not on {platform.system()} {platform.machine()}")
    if root.exists() and not (root / "lib" / "wizzy").is_dir():
        sys.exit(f"{root} exists and is not a staged toolchain")
    sysroot = Path(rustc("--print", "sysroot").strip())
    host = next(line.split()[1] for line in rustc("-vV").splitlines() if line.startswith("host:"))
    rustlib = sysroot / "lib" / "rustlib"

    cargo_home = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")).resolve()
    remap = "\x1f".join((f"--remap-path-prefix={ROOT}=.", f"--remap-path-prefix={cargo_home}=cargo"))
    cargo_build("-p", "wizbin", "--target", target, env={**os.environ, "CARGO_ENCODED_RUSTFLAGS": remap})
    cargo_build("-p", "wzi")

    shutil.rmtree(root, ignore_errors=True)
    wizzy = root / "lib" / "wizzy"
    files = wizzy / target
    for directory in (root / "bin", wizzy / "bin", wizzy / "lib", files):
        directory.mkdir(parents=True)
    shutil.copy2(ROOT / "target" / "release" / f"wzi{EXE}", root / "bin")
    shutil.copy2(rustlib / host / "bin" / f"rust-lld{EXE}", wizzy / "bin")
    for library in (sysroot / "lib").glob("libLLVM*"):
        shutil.copy2(library, wizzy / "lib", follow_symlinks=False)
    for library in (sysroot / "bin").glob("libLLVM*.dll"):
        shutil.copy2(library, wizzy / "bin")
    for item in (rustlib / target / "lib" / "self-contained").iterdir():
        shutil.copy2(item, files)
    if target.endswith("windows-gnu"):
        for start in ("rsbegin.o", "rsend.o"):
            shutil.copy2(rustlib / target / "lib" / start, files)
    archive = files / "libwizbin.a"
    shutil.copy2(ROOT / "target" / target / "release" / "libwizbin.a", archive)
    print(f"libwizbin.a {target} sha256 {hashlib.sha256(archive.read_bytes()).hexdigest()}")
    print(f"staged {root}")


def main() -> None:
    parser = argparse.ArgumentParser(description="Stage a toolchain that `wzi build` links executables with.")
    parser.add_argument("root", type=Path)
    stage(parser.parse_args().root.resolve())


if __name__ == "__main__":
    main()
