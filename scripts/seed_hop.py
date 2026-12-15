"""Rebuild a successor compiler with its predecessor and the source of its new substrate."""

from __future__ import annotations

from dataclasses import dataclass
from pathlib import Path
import shutil
import subprocess
import sys

from bootstrap_artifacts import INPUTS, fingerprint, link_inputs, tree_fingerprint
from toolchain import EXE, IMAGE_HOST


@dataclass(frozen=True)
class Compiler:
    binary: Path
    toolchain: Path

    def build(self, source: Path, directory: Path, name: str, *,
              package: dict, standard: dict | None) -> tuple[Path, Path]:
        shutil.copytree(source, directory / "compiler")
        require_match("compiler sources", tree_fingerprint(directory / "compiler"), package)
        library = self.toolchain / "lib" / "wizzy"
        staged = directory / "toolchain" / "lib" / "wizzy"
        shutil.copytree(library / "std", staged / "std")
        shutil.copyfile(library / "toolchain.toml", staged / "toolchain.toml")
        if standard is not None:
            require_match("compiler inputs", tree_fingerprint(directory / "toolchain"), standard)
        image = directory / f"{name}.wzm"
        executable = directory / f"{name}{EXE}"
        with image.open("xb") as stream:
            subprocess.run(
                [self.binary, "--toolchain", "toolchain", "internal", "project-image", "compiler"],
                cwd=directory, env={}, stdout=stream, check=True,
            )
        subprocess.run(
            [self.toolchain / IMAGE_HOST, "build", image, "--output", executable],
            cwd=directory, env={}, check=True,
        )
        return image, executable


def require_match(name: str, actual: object, expected: object) -> None:
    if actual != expected:
        raise ValueError(f"compiler hop differs at {name}")


def rebuild(previous: Path, root: Path, env: dict[str, str], parent: dict,
            expected: dict | None) -> tuple[dict, dict]:
    compiler = root / "source" / "compiler"
    tools = root / "toolchain"
    artifacts = {}

    def retain(name, value):
        if expected is not None:
            require_match(name, value, expected.get(name))
        artifacts[name] = value

    for name in INPUTS:
        retain(name, fingerprint(root / "source" / name))
    retain("compiler", tree_fingerprint(compiler))
    old = Compiler(previous / "builds" / "first" / f"B{EXE}", previous / "toolchain")
    require_match("parent compiler", fingerprint(old.binary), parent["compiler"])
    bridge = root / "builds" / "bridge"
    image, a = old.build(compiler, bridge, "A", package=artifacts["compiler"], standard=parent["toolchain"])
    retain("A.wzm", fingerprint(image))
    retain("A", fingerprint(a))

    subprocess.run(
        [sys.executable, "scripts/toolchain.py", tools, "--bootstrap-compiler", a],
        cwd=root / "source", env=env, check=True,
    )
    retain("substrate", link_inputs(tools))
    host = {"image_host": fingerprint(tools / IMAGE_HOST), "host_tools": tree_fingerprint(tools / "bin")}
    first = root / "builds" / "first"
    second = root / "builds" / "second"
    image, b = Compiler(a, tools).build(
        compiler, first, "B", package=artifacts["compiler"], standard=expected["toolchain"] if expected else None,
    )
    retain("B.wzm", fingerprint(image))
    retain("B", fingerprint(b))
    retain("toolchain", tree_fingerprint(first / "toolchain"))
    image, c = Compiler(b, tools).build(
        compiler, second, "C", package=artifacts["compiler"], standard=artifacts["toolchain"],
    )
    retain("C.wzm", fingerprint(image))
    retain("C", fingerprint(c))
    require_match("B and C images", artifacts["B.wzm"], artifacts["C.wzm"])
    require_match("B and C executables", artifacts["B"], artifacts["C"])
    for directory in (bridge, first, second):
        require_match("compiler sources", tree_fingerprint(directory / "compiler"), artifacts["compiler"])
    require_match("compiler inputs", tree_fingerprint(second / "toolchain"), artifacts["toolchain"])
    if expected is not None:
        require_match("artifact set", artifacts, expected)
    return artifacts, host
