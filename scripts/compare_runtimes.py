"""Compare runtime bytes from a registry checkout and a clean, offline vendor build."""

import hashlib
import os
from pathlib import Path
import subprocess
import sys
import tempfile

from seed import extract
from toolchain import ROOT, RUNTIME_ARCHIVES


def build(checkout, output, env):
    subprocess.run([sys.executable, "scripts/toolchain.py", "--archives-only", output],
                   cwd=checkout, env=env, check=True)


def digest(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def diagnose(archive):
    # A diagnostic only. Byte equality also covers the index, order and duplicate members.
    with tempfile.TemporaryDirectory() as unpacked:
        subprocess.run(["ar", "x", archive], cwd=unpacked, check=True)
        return {file.name: digest(file) for file in Path(unpacked).iterdir()}


def explain(left, right):
    first, second = diagnose(left), diagnose(right)
    changed = sorted(name for name in first.keys() & second.keys() if first[name] != second[name])
    print(f"{left.name}: {len(changed)} members changed in place", flush=True)
    for name in changed[:20]:
        print(f"  {name}: {first[name]} -> {second[name]}")
    for label, only in [("registry", first.keys() - second.keys()), ("vendor", second.keys() - first.keys())]:
        print(f"{label} only: {len(only)} members")
        for name in sorted(only)[:20]:
            print(f"  {name}")


def compare(directory):
    source = directory / "source.tar"
    checkout = directory / "checkout"
    subprocess.run(["git", "archive", "--format=tar", "-o", source, "HEAD"], cwd=ROOT, check=True)
    extract(source, checkout)
    home = directory / "cargo-home"
    home.mkdir()
    with (home / "config.toml").open("wb") as config:
        subprocess.run(["cargo", "vendor", "--locked", "--versioned-dirs", directory / "vendor"],
                       cwd=checkout, stdout=config, check=True)
    original = directory / "registry"
    rebuilt = directory / "replay"
    env = dict(os.environ)
    env.pop("CARGO_TARGET_DIR", None)
    build(ROOT, original, env)
    build(checkout, rebuilt, {**env, "CARGO_HOME": str(home), "CARGO_NET_OFFLINE": "true"})
    differences = []
    for name in RUNTIME_ARCHIVES.values():
        left, right = original / name, rebuilt / name
        a, b = digest(left), digest(right)
        print(f"{name}: registry {a}, vendor {b}")
        if a != b:
            differences.append(name)
            explain(left, right)
    if differences:
        raise SystemExit("runtime archives differ: " + ", ".join(differences))


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as work:
        compare(Path(work).resolve())
