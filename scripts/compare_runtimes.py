"""Compare runtime bytes from a registry checkout and a clean, offline vendor build."""

from collections import Counter
from difflib import unified_diff
import hashlib
from itertools import islice
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
from typing import NamedTuple

from seed import extract
from toolchain import ROOT, RUNTIME_ARCHIVES


def build(checkout, output, target, env):
    env = {**env, "CARGO_TARGET_DIR": str(target), "CARGO_BUILD_BUILD_DIR": str(target)}
    subprocess.run([sys.executable, "scripts/toolchain.py", "--archives-only", output],
                   cwd=checkout, env=env, check=True)


def digest(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


class Member(NamedTuple):
    offset: int
    size: int
    sha256: str


def archive_members(archive):
    """Read regular ar members in order, including repeated names."""
    members = {}
    occurrences = Counter()
    names = b""
    with archive.open("rb") as source:
        if source.read(8) != b"!<arch>\n":
            raise ValueError(f"expected a regular archive: {archive}")
        end = source.seek(0, os.SEEK_END)
        source.seek(8)
        while source.tell() < end:
            header = source.read(60)
            if len(header) != 60 or header[58:] != b"`\n":
                raise ValueError(f"invalid member header in {archive}")
            name = header[:16].rstrip()
            size = int(header[48:58])
            next_header = source.tell() + size + size % 2
            if size < 0 or next_header > end:
                raise ValueError(f"invalid member size in {archive}")
            if name == b"//":
                names = source.read(size)
            elif name not in (b"/", b"/SYM64/"):
                if name.startswith(b"#1/"):
                    length = int(name[3:])
                    if not 0 <= length <= size:
                        raise ValueError(f"invalid embedded member name in {archive}")
                    name = source.read(length).rstrip(b"\0")
                    size -= length
                elif name.startswith(b"/"):
                    start = int(name[1:])
                    last = names.find(b"/\n", start)
                    if not 0 <= start < last:
                        raise ValueError(f"invalid member name reference in {archive}")
                    name = names[start:last]
                else:
                    name = name.rstrip(b"/")
                if name not in (b"__.SYMDEF", b"__.SYMDEF SORTED", b"__.SYMDEF_64", b"__.SYMDEF_64 SORTED"):
                    member_name = os.fsdecode(name)
                    occurrences[member_name] += 1
                    offset = source.tell()
                    payload_hash = hashlib.sha256(source.read(size)).hexdigest()
                    members[member_name, occurrences[member_name]] = Member(offset, size, payload_hash)
            source.seek(next_header)
    return members


SECTION = re.compile(
    r"^\s*\[\s*\d+\]\s+(\S+)\s+(\S+)\s+[0-9a-f]+\s+([0-9a-f]+)\s+([0-9a-f]+)"
    r"\s+[0-9a-f]+\s*(\S*)\s+\d+\s+\d+\s+(\d+)\s*$",
    re.MULTILINE,
)
SOURCE_PATH = re.compile(
    rb"(?:[A-Za-z]:[\\/]|/|\./|(?:cargo-registry|cargo-build|target)/)"
    rb"[-a-zA-Z0-9_./\\+@%=]+?\.(?:rs|toml|cc|cpp|c|h|o|a)(?![a-zA-Z0-9_])"
)


def object_details(archive, member, object_file):
    with archive.open("rb") as source:
        source.seek(member.offset)
        payload = source.read(member.size)
    paths = {match.decode("ascii") for match in SOURCE_PATH.findall(payload)}
    if not payload.startswith(b"\x7fELF"):
        return {}, [], paths
    object_file.write_bytes(payload)
    report = subprocess.run(
        ["readelf", "-W", "-S", "-r", object_file], check=True,
        capture_output=True, text=True, errors="replace", env={**os.environ, "LC_ALL": "C"},
    ).stdout
    count = Counter()
    sections = {}
    for name, kind, offset, size, flags, align in SECTION.findall(report):
        start, length = int(offset, 16), int(size, 16)
        content = b"" if kind == "NOBITS" else payload[start:start + length]
        count[name] += 1
        sections[name, count[name]] = (kind, length, flags, align, hashlib.sha256(content).hexdigest())
    relocations = [re.sub(r" at offset 0x[0-9a-f]+", "", line.strip()) for line in report.splitlines()
                   if line.startswith("Relocation section") or re.match(r"^\s*[0-9a-f]+\s+[0-9a-f]+\s+R_", line)]
    return sections, relocations, paths


def explain_member(left, right, first, second):
    with tempfile.TemporaryDirectory() as directory:
        old_sections, old_relocs, old_paths = object_details(left, first, Path(directory) / "registry.o")
        new_sections, new_relocs, new_paths = object_details(right, second, Path(directory) / "vendor.o")
    sections = [key for key in dict.fromkeys((*old_sections, *new_sections))
                if old_sections.get(key) != new_sections.get(key)]
    for name, occurrence in sections[:16]:
        old, new = (table.get((name, occurrence)) for table in (old_sections, new_sections))
        print(f"    section {name}#{occurrence}: {old} -> {new}")
    diff = unified_diff(old_relocs, new_relocs, "registry relocations", "vendor relocations", n=0, lineterm="")
    for line in islice(diff, 16):
        print(f"    {line[:240]}")
    for label, paths in (("registry", old_paths - new_paths), ("vendor", new_paths - old_paths)):
        for path in sorted(paths)[:8]:
            print(f"    {label} path: {path[:240]}")


def explain(left, right):
    first, second = archive_members(left), archive_members(right)
    changed = [key for key in first if key in second and first[key].sha256 != second[key].sha256]
    if list(first) != list(second):
        for index, (a, b) in enumerate(zip(first, second), 1):
            if a != b:
                print(f"{left.name}: member order first differs at #{index}: {a} -> {b}")
                break
        else:
            print(f"{left.name}: member count differs: {len(first)} -> {len(second)}")
    elif not changed:
        print(f"{left.name}: ordered member payloads match and archive metadata differs")
    print(f"{left.name}: {len(changed)} members changed in place", flush=True)
    for key in changed[:20]:
        a, b = first[key], second[key]
        print(f"  {key[0]}#{key[1]}: {a.size} bytes {a.sha256} -> {b.size} bytes {b.sha256}")
    for label, before, after in (("registry", first, second), ("vendor", second, first)):
        only = [key for key in before if key not in after]
        print(f"{label} only: {len(only)} members")
        for name, occurrence in only[:20]:
            print(f"  {name}#{occurrence}")
    for key in changed[:3]:
        print(f"  {key[0]}#{key[1]} details")
        try:
            explain_member(left, right, first[key], second[key])
        except (OSError, subprocess.CalledProcessError) as error:
            print(f"    could not inspect ELF sections and relocations: {error}")


def compare(directory):
    source = directory / "source.tar"
    commit = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()
    tree = subprocess.check_output(["git", "rev-parse", f"{commit}^{{tree}}"], cwd=ROOT, text=True).strip()
    print(f"source commit {commit}, tree {tree}", flush=True)
    subprocess.run(["git", "archive", "--format=tar", "-o", source, commit], cwd=ROOT, check=True)
    registry_checkout = directory / "registry-src"
    vendor_checkout = directory / "vendor-src"
    extract(source, registry_checkout)
    extract(source, vendor_checkout)
    home = directory / "cargo-home"
    home.mkdir()
    with (home / "config.toml").open("wb") as config:
        subprocess.run(["cargo", "vendor", "--locked", "--versioned-dirs", directory / "vendor"],
                       cwd=vendor_checkout, stdout=config, check=True)
    original = directory / "registry"
    rebuilt = directory / "replay"
    env = dict(os.environ)
    build(registry_checkout, original, directory / "registry-target", env)
    build(vendor_checkout, rebuilt, directory / "vendor-target",
          {**env, "CARGO_HOME": str(home), "CARGO_NET_OFFLINE": "true"})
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
