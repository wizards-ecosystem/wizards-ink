"""Stage a toolchain that `wzi build` links executables with, from this checkout and the pinned Rust toolchain.

    python3 scripts/toolchain.py <root>
    python3 scripts/toolchain.py <root> --frontend wizzy
    python3 scripts/toolchain.py <root> --bootstrap-compiler <compiler-A>

The bootstrap mode stages the substrate and omits bin/wzi for the caller to rebuild.
<root>/bin/wzi finds wizhost and rust-lld in lib/wizzy/bin/ and the Linux LLVM library in
lib/wizzy/lib/. The target directory under lib/wizzy/ holds the core and component archives,
C library and start files. The same installation includes std/, skill/ and toolchain.toml
with the release, target and language levels. Staging prints both archive SHA-256 digests.
Linux staging needs a musl C compiler for Wasmtime's helper.
Windows staging needs the pinned Windows GNU host toolchain's MinGW component.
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
from collections.abc import Mapping
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
EXE = ".exe" if os.name == "nt" else ""
IMAGE_HOST = Path("lib") / "wizzy" / "bin" / f"wizhost{EXE}"
TARGETS = {
    ("Linux", "x86_64"): "x86_64-unknown-linux-musl",
    ("Windows", "AMD64"): "x86_64-pc-windows-gnu",
}
HOST_TARGETS = {
    "x86_64-unknown-linux-musl": {"x86_64-unknown-linux-gnu", "x86_64-unknown-linux-musl"},
    "x86_64-pc-windows-gnu": {"x86_64-pc-windows-msvc", "x86_64-pc-windows-gnu"},
}
RUNTIME_ARCHIVES = {"wizbin": "libwizbin.a", "wizbin-component": "libwizbin_component.a"}
WINDOWS_RUST_FILES = (
    "crt2.o", "rsbegin.o", "rsend.o",
    "libkernel32.a", "libntdll.a", "libuserenv.a", "libws2_32.a", "libdbghelp.a", "libgcc_eh.a",
    "libpthread.a", "libmsvcrt.a", "libmingwex.a", "libmingw32.a", "libgcc.a", "libuser32.a",
)
WINDOWS_IMPORT_ARCHIVES = {"libwindows.0.52.0.a", "libwindows.0.53.0.a"}


def rustc(*args: str) -> str:
    return subprocess.run(["rustc", *args], cwd=ROOT, check=True, capture_output=True, text=True).stdout


def cargo_build(*args: str, env: dict[str, str] | None = None) -> None:
    subprocess.run(["cargo", "build", "--release", "--locked", *args], cwd=ROOT, check=True, env=env)


def musl_compiler(target: str, env: Mapping[str, str]) -> str | None:
    """The C compiler `env` gives Wasmtime's helper."""
    for name in (f"CC_{target}", f"CC_{target.replace('-', '_')}"):
        if env.get(name):
            return env[name]
    path = env.get("PATH")
    return shutil.which("x86_64-linux-musl-gcc", path=path) or shutil.which("musl-gcc", path=path)


def musl_compiler_env(target: str, host: str) -> dict[str, str]:
    dashed = f"CC_{target}"
    underscored = f"CC_{target.replace('-', '_')}"
    flags_key = f"CFLAGS_{target}"
    baseline = ("-march=x86-64", "-mtune=generic", "-g0", "-fno-ident")
    env = {flags_key: " ".join((os.environ.get(flags_key, ""), *baseline)).strip()}
    if os.environ.get(dashed) or os.environ.get(underscored):
        return env
    compiler = musl_compiler(target, os.environ)
    if compiler is None and host == target:
        compiler = shutil.which("cc")
    if compiler is None:
        sys.exit(f"{target} component runtime requires a musl C compiler; install musl-tools or set {underscored}")
    compiler = str(Path(compiler).absolute())
    probe = subprocess.run(
        [compiler, *baseline, "-E", "-x", "c", "-o", os.devnull, "-"],
        input=(
            "#include <stdint.h>\n#include <stdlib.h>\n"
            "#if defined(__GLIBC__) || !defined(__x86_64__) || !defined(__linux__) || UINTPTR_MAX != UINT64_MAX\n"
            "#error expected x86-64 Linux musl headers\n#endif\n"
        ),
        text=True, capture_output=True, cwd=ROOT,
    )
    if probe.returncode:
        sys.exit(f"{compiler} cannot preprocess for {target}: {probe.stderr.strip()}")
    return {**env, dashed: compiler}


def toolchain_file(named: Path, report: tuple[str | Path, ...]) -> str:
    def ask(*command: str | Path) -> str:
        return subprocess.run(command, check=True, capture_output=True, text=True).stdout

    release = ask(named, "--version").split()[1]
    levels = json.loads(ask(*report))
    stated = {"release": release, "target": platform.system().lower(), "current": levels["current"]}
    if levels["previous"] is not None:
        stated["previous"] = levels["previous"]
    lines = [f"{key} = {json.dumps(value)}" for key, value in stated.items()]
    lines.append(f"levels = [{', '.join(json.dumps(level) for level in levels['supported'])}]")
    return "".join(f"{line}\n" for line in lines)


def standard_sources(root: Path) -> tuple[Path, ...]:
    sources = root / "crates" / "wizc" / "src"
    tables = root / "crates" / "wizir" / "src"
    return (
        sources / "prelude.wzi",
        *sorted((sources / "standard").glob("*.wzi")),
        sources / "standard" / "explanations.md",
        tables / "language.toml",
        tables / "instructions.toml",
    )


def stage_library(library: Path, named: Path, report: tuple[str | Path, ...] | None = None) -> None:
    standard = library / "std"
    standard.mkdir(parents=True)
    for path in standard_sources(ROOT):
        shutil.copy2(path, standard)
    (library / "toolchain.toml").write_text(toolchain_file(named, report or (named, "levels", "--json")), encoding="utf-8")


def check_standard(compiler: Path, toolchain: Path | None = None) -> None:
    command = [str(compiler)]
    if toolchain is not None:
        command.extend(("--toolchain", str(toolchain)))
    checked = subprocess.run(
        [*command, "check", "--std", "--deny-warnings"],
        capture_output=True, text=True,
    )
    if checked.returncode:
        sys.exit(f"{compiler.name} refused the staged standard library:\n{checked.stdout}{checked.stderr}")


def build_frontend(seed: Path) -> None:
    first = seed.with_name(f"A{EXE}")
    candidate = seed.with_name(f"B{EXE}")
    image = seed.with_name("B.wzm")
    subprocess.run(
        [str(seed), "build", "--offline", "--output", str(first)], cwd=ROOT / "compiler", check=True,
    )
    # `wzi build` spells source paths differently, so its executable would not match the bootstrap's B.
    with image.open("xb") as output:
        subprocess.run([str(first), "internal", "project-image", "compiler"], cwd=ROOT, stdout=output, check=True)
    subprocess.run(
        [str(seed.parent.parent / IMAGE_HOST), "build", str(image), "--output", str(candidate)], check=True,
    )
    check_standard(candidate)
    candidate.replace(seed)
    first.unlink()
    image.unlink()


def stage(
    root: Path, binary_target: str | None, *, archives_only: bool = False,
    wizzy_frontend: bool = False, rehearsal_level: bool = False,
    bootstrap_compiler: Path | None = None,
) -> None:
    if root.exists() or root.is_symlink():
        sys.exit(f"{root} already exists")
    target = TARGETS.get((platform.system(), platform.machine()))
    if target is None:
        sys.exit(f"executables are built on x86-64 Linux and Windows, not on {platform.system()} {platform.machine()}")
    if binary_target is not None and binary_target not in HOST_TARGETS[target]:
        sys.exit(f"{binary_target} cannot run the toolchain for {target}")
    sysroot = Path(rustc("--print", "sysroot").strip())
    release = dict(line.split(": ", 1) for line in rustc("-vV").splitlines() if ": " in line)
    host = release["host"]
    component_env = musl_compiler_env(target, host) if target.endswith("linux-musl") else {}
    target_lib = Path(rustc("--print", "target-libdir", "--target", target).strip())
    target_files = {path.name: path for path in (target_lib / "self-contained").iterdir()}
    windows = target.endswith("windows-gnu")
    if windows:
        for name in WINDOWS_RUST_FILES:
            target_files.setdefault(name, target_lib / name)
        missing = [name for name in WINDOWS_RUST_FILES if not target_files[name].is_file()]
        if missing:
            sys.exit(f"stage Windows with the pinned {target} Rust host toolchain and rust-mingw component "
                     f"(missing {', '.join(missing)})")
    staged_binaries = ["wizrun", "wizfiles"]
    binaries = ["-p", "wizhost", "-p", "wizrun"]
    if bootstrap_compiler is None:
        staged_binaries.append("wzi")
        binaries.extend(("-p", "wzi"))
    if rehearsal_level:
        binaries.extend(("--features", "wzi/rehearsal-level"))
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", target], cwd=ROOT
    ))
    cargo_target = Path(metadata["target_directory"])
    registry_roots = set()
    windows_imports = {}
    for package in metadata["packages"]:
        if package["source"] != "registry+https://github.com/rust-lang/crates.io-index":
            continue
        directory = Path(package["manifest_path"]).parent
        if directory.name != f'{package["name"]}-{package["version"]}':
            raise ValueError(f"registry sources need versioned directories: {directory}")
        registry_roots.add(directory.parent.resolve())
        if windows and package["name"] == "windows_x86_64_gnu":
            for path in (directory / "lib").glob("libwindows.*.a"):
                if path.name in WINDOWS_IMPORT_ARCHIVES:
                    windows_imports[path.name] = path
    if windows:
        missing = WINDOWS_IMPORT_ARCHIVES - windows_imports.keys()
        if missing:
            sys.exit(f"missing locked Windows GNU import archives: {', '.join(sorted(missing))}")
        target_files.update(windows_imports)
    binary_directory = cargo_target
    if binary_target is not None:
        binaries.extend(("--target", binary_target))
        binary_directory /= binary_target

    cargo_home = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")).resolve()
    prefixes = [(str(ROOT), "."), (str(cargo_home), "cargo"), (str(cargo_target), "target")]
    prefixes.extend((str(path), "cargo-registry") for path in sorted(registry_roots))
    # With the rust-src component installed, rustc names the standard library's files by where they lie.
    prefixes.append((str(sysroot / "lib" / "rustlib" / "src" / "rust"), f"/rustc/{release['commit-hash']}"))
    runtime_env = dict(os.environ)
    if windows:
        flags = (f"--remap-path-prefix={path}={name}" for path, name in prefixes)
        runtime_env["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join(flags)
    else:
        # Keep checkout and vendor paths out of Cargo's unit hashes as well as
        # rustc's source locations. The wrapper also remaps each generated OUT_DIR.
        # Cargo reads neither, so a flag names the mapping and an archive built under another is rebuilt.
        wrapper = ROOT / "scripts" / "runtime_rustc.py"
        names = json.dumps(sorted({name for _, name in prefixes})).encode()
        mapping = hashlib.sha256(wrapper.read_bytes() + names).hexdigest()
        runtime_env.update({
            "CARGO_ENCODED_RUSTFLAGS": f'-Ctarget-cpu=x86-64\x1f--cfg=wizzy_paths="{mapping}"',
            "RUSTC_WRAPPER": str(wrapper),
            "WIZZY_RUNTIME_PREFIXES": json.dumps(prefixes),
        })
    for package in RUNTIME_ARCHIVES:
        env = runtime_env if package == "wizbin" else {**runtime_env, **component_env}
        cargo_build("--offline", "-p", package, "--target", target, env=env)
    if archives_only:
        root.mkdir(parents=True)
        for name in RUNTIME_ARCHIVES.values():
            shutil.copy2(cargo_target / target / "release" / name, root / name)
        return
    cargo_build(*binaries, env={**os.environ, **component_env} if (binary_target or host) == target else None)

    root.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=f".{root.name}-", dir=root.parent) as temporary:
        stage_root = Path(temporary) / root.name
        wizzy = stage_root / "lib" / "wizzy"
        files = wizzy / target
        for directory in (stage_root / "bin", wizzy / "bin", wizzy / "lib", files):
            directory.mkdir(parents=True)
        for binary in staged_binaries:
            shutil.copy2(binary_directory / "release" / f"{binary}{EXE}", stage_root / "bin")
        shutil.copy2(binary_directory / "release" / IMAGE_HOST.name, stage_root / IMAGE_HOST)
        rustlib = sysroot / "lib" / "rustlib"
        shutil.copy2(rustlib / host / "bin" / f"rust-lld{EXE}", wizzy / "bin")
        for notice in ("COPYRIGHT.html", "COPYRIGHT-library.html"):
            shutil.copy2(sysroot / "share" / "doc" / "rust" / notice, wizzy)
        for library in (sysroot / "lib").glob("libLLVM*"):
            shutil.copy2(library, wizzy / "lib")
        for library in (sysroot / "bin").glob("libLLVM*.dll"):
            shutil.copy2(library, wizzy / "bin")
        for item in target_files.values():
            shutil.copy2(item, files)
        shutil.copytree(ROOT / "crates" / "wzi" / "skill", wizzy / "skill")
        if bootstrap_compiler is not None:
            stage_library(wizzy, stage_root / IMAGE_HOST, (bootstrap_compiler, "internal", "levels"))
            check_standard(bootstrap_compiler, stage_root)
        else:
            seed = stage_root / "bin" / f"wzi{EXE}"
            stage_library(wizzy, seed)
            check_standard(seed)
        digests = {}
        for name in RUNTIME_ARCHIVES.values():
            archive = files / name
            shutil.copy2(cargo_target / target / "release" / name, archive)
            with archive.open("rb") as data:
                digests[name] = hashlib.file_digest(data, "sha256").hexdigest()
        if wizzy_frontend:
            build_frontend(seed)
        stage_root.rename(root)
    for name, digest in digests.items():
        print(f"{name} {target} sha256 {digest}")
    print(f"staged {root}")


def main() -> None:
    parser = argparse.ArgumentParser(description="Stage a toolchain that `wzi build` links executables with.")
    parser.add_argument("root", type=Path)
    parser.add_argument("--target", help="Cargo target for the host binaries")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--archives-only", action="store_true", help="build only the runtime archives for comparison")
    mode.add_argument("--frontend", choices=("stage0", "wizzy"), default="stage0",
                      help="install the seed or the compiler rebuilt by the Wizzy frontend")
    mode.add_argument("--bootstrap-compiler", type=Path,
                      help="stage a new substrate for an existing compiler without building stage 0")
    parser.add_argument("--rehearsal-level", action="store_true",
                        help="enable the test-only language level for a disposable migration rehearsal")
    args = parser.parse_args()
    if args.archives_only and args.rehearsal_level:
        parser.error("--rehearsal-level needs a compiler and cannot be used with --archives-only")
    if args.bootstrap_compiler is not None and args.rehearsal_level:
        parser.error("--rehearsal-level cannot be used with --bootstrap-compiler")
    if args.bootstrap_compiler is not None and not args.bootstrap_compiler.is_file():
        parser.error(f"--bootstrap-compiler is not a file: {args.bootstrap_compiler}")
    stage(
        args.root.absolute(), args.target, archives_only=args.archives_only,
        wizzy_frontend=args.frontend == "wizzy", rehearsal_level=args.rehearsal_level,
        bootstrap_compiler=args.bootstrap_compiler.absolute() if args.bootstrap_compiler else None,
    )


if __name__ == "__main__":
    main()
