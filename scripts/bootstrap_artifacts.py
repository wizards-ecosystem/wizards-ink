"""The bytes compared across independent bootstrap runs. Never use a retained binary as an input."""

import hashlib
import json
import platform
import shutil
import subprocess
import tempfile
from pathlib import Path

from toolchain import EXE, IMAGE_HOST, ROOT, RUNTIME_ARCHIVES, TARGETS


def fingerprint(path):
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"expected a regular bootstrap file: {path}")
    with path.open("rb") as source:
        return {"bytes": path.stat().st_size, "sha256": hashlib.file_digest(source, "sha256").hexdigest()}


def source_archive(path: Path, revision: str) -> dict:
    def resolve(ref: str) -> str:
        return subprocess.check_output(
            ["git", "rev-parse", "--verify", "--end-of-options", ref], cwd=ROOT, text=True,
        ).strip()

    commit = resolve(f"{revision}^{{commit}}")
    tree = resolve(f"{commit}^{{tree}}")
    subprocess.run(
        ["git", "-c", "tar.umask=0022", "archive", "--format=tar", "-o", path, commit],
        cwd=ROOT, check=True,
    )
    return {"revision": commit, "tree": tree, "sha256": fingerprint(path)["sha256"]}


def provenance():
    if not (ROOT / ".git").exists():
        return None
    with tempfile.TemporaryDirectory() as temporary:
        source = source_archive(Path(temporary) / "source.tar", "HEAD")
    dirty = subprocess.check_output(["git", "status", "--porcelain"], cwd=ROOT)
    return {**source, "dirty": bool(dirty)}


def tree_fingerprint(root, *, exclude_file=None):
    if not root.is_dir() or root.is_symlink():
        raise ValueError(f"expected a source directory: {root}")
    return files_fingerprint(root, root.rglob("*"), exclude_file=exclude_file)


def standard_fingerprint(toolchain: Path):
    library = toolchain / "lib" / "wizzy"
    standard = library / "std"
    metadata = library / "toolchain.toml"
    if not standard.is_dir() or not metadata.is_file():
        raise ValueError(f"incomplete compiler inputs: {toolchain}")
    return files_fingerprint(toolchain, [standard, *standard.rglob("*"), metadata])


def files_fingerprint(root, paths, *, exclude_file=None):
    digest = hashlib.sha256()
    count = 0
    for path in sorted(paths):
        if path.is_symlink():
            raise ValueError(f"symlink in bootstrap inputs: {path}")
        if path.is_file():
            if path == exclude_file:
                continue
            relative = path.relative_to(root).as_posix().encode("utf-8")
            digest.update(len(relative).to_bytes(8, "big"))
            digest.update(relative)
            with path.open("rb") as source:
                digest.update(hashlib.file_digest(source, "sha256").digest())
            count += 1
        elif not path.is_dir():
            raise ValueError(f"non-regular bootstrap input: {path}")
    return {"files": count, "sha256": digest.hexdigest()}


def link_inputs(toolchain: Path):
    target = TARGETS[(platform.system(), platform.machine())]
    substrate = toolchain / "lib" / "wizzy" / target
    linker = substrate.parent / "bin" / f"rust-lld{EXE}"
    return {
        "target": target,
        "rust-lld": fingerprint(linker),
        "linker-bin": tree_fingerprint(substrate.parent / "bin", exclude_file=toolchain / IMAGE_HOST),
        "linker-libraries": tree_fingerprint(substrate.parent / "lib"),
        **{f"link/{path.name}": fingerprint(path) for path in sorted(substrate.iterdir())
           if path.name not in RUNTIME_ARCHIVES.values()},
        **{name: fingerprint(substrate / name) for name in RUNTIME_ARCHIVES.values()},
    }


def require_fixed_point(items):
    for left, right in (("first/A", "second/A"), ("B", "C"), ("B.wzm", "C.wzm")):
        if items[left] != items[right]:
            raise ValueError(f"retained outputs disagree: {left} and {right}")


def artifacts(out):
    """Input and output digests that must survive a rebuild in another directory."""
    first = out / "builds" / "first"
    second = out / "builds" / "second"
    items = {
        **link_inputs(out / "toolchain"),
        "Cargo.lock": fingerprint(out / "inputs" / "Cargo.lock"),
        "rust-toolchain.toml": fingerprint(out / "inputs" / "rust-toolchain.toml"),
        "compiler": tree_fingerprint(first / "compiler"),
        "toolchain": tree_fingerprint(first / "toolchain"),
        "first/A": fingerprint(first / f"A{EXE}"),
        "second/A": fingerprint(second / f"A{EXE}"),
        "B": fingerprint(first / f"B{EXE}"),
        "C": fingerprint(second / f"C{EXE}"),
        "B.wzm": fingerprint(first / "B.wzm"),
        "C.wzm": fingerprint(second / "C.wzm"),
    }
    require_fixed_point(items)
    for name in ("compiler", "toolchain"):
        if items[name] != tree_fingerprint(second / name):
            raise ValueError(f"bootstrap source copies differ: {name}")
    return items


INPUTS = ("Cargo.lock", "rust-toolchain.toml")


def capture_inputs(out: Path):
    """Retain the checkout inputs before any build starts."""
    inputs = out / "inputs"
    inputs.mkdir(parents=True)
    for name in INPUTS:
        shutil.copyfile(ROOT / name, inputs / name)


def verify_sources(root: Path, items: dict):
    for name in INPUTS:
        if fingerprint(root / name) != items[name]:
            raise ValueError(f"the source differs from the bootstrap input: {name}")
    if tree_fingerprint(root / "compiler") != items["compiler"]:
        raise ValueError("the current compiler package differs from the bootstrap input")


def verify_checkout(source, items):
    """The generation comparison uses the current checkout as well as retained artifacts."""
    verify_sources(ROOT, items)
    if source != provenance():
        raise ValueError("the checkout differs from the bootstrap source revision or working tree state")


def read_manifest(path: Path):
    record = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(record, dict) or record.get("kind") != "wizzy-bootstrap-v1":
        raise ValueError(f"not a Wizzy bootstrap manifest: {path}")
    items = record.get("artifacts")
    if not isinstance(items, dict) or not items:
        raise ValueError(f"missing bootstrap artifacts: {path}")
    return record


def expected(path: Path):
    return read_manifest(path)["artifacts"]


def released_compiler(path: Path, commit: str, checkout: Path) -> str:
    """The SHA-256 of the compiler a clean bootstrap of `commit` reproduced."""
    manifest = read_manifest(path)
    source = manifest.get("source")
    if not isinstance(source, dict) or source.get("revision") != commit:
        raise ValueError("the bootstrap manifest is for another commit")
    if source.get("dirty") is not False:
        raise ValueError("the bootstrap manifest does not come from a clean checkout")
    items = manifest["artifacts"]
    require_fixed_point(items)
    verify_sources(checkout, items)
    return items["B"]["sha256"]


def verify_retained(out: Path, original: dict | None = None):
    """Bind the comparison to the same clean checkout and retained run at every stage."""
    manifest = read_manifest(out / "manifest.json")
    if original is not None and manifest != original:
        raise ValueError("the bootstrap manifest changed during the generation comparison")
    source = manifest.get("source")
    if not isinstance(source, dict) or source.get("dirty") is not False:
        raise ValueError("the generation comparison requires a bootstrap from a clean Git checkout")
    verify_products(out, manifest)
    verify_checkout(source, manifest["artifacts"])
    return manifest


def verify_products(out: Path, manifest: dict):
    if artifacts(out) != manifest["artifacts"]:
        raise ValueError("the retained artifacts differ from the bootstrap manifest")
    if fingerprint(out / "toolchain" / "bin" / f"wzi{EXE}") != manifest.get("host"):
        raise ValueError("the retained stage-0 compiler differs from the bootstrap manifest")
    if tree_fingerprint(out / "toolchain" / "bin") != manifest.get("host_tools"):
        raise ValueError("the retained host tools differ from the bootstrap manifest")
    if fingerprint(out / "toolchain" / IMAGE_HOST) != manifest.get("image_host"):
        raise ValueError("the retained image host differs from the bootstrap manifest")


def record(out, source, reference):
    items = artifacts(out)
    verify_checkout(source, items)
    host = fingerprint(out / "toolchain" / "bin" / f"wzi{EXE}")
    data = {
        "kind": "wizzy-bootstrap-v1", "host": host, "source": source, "artifacts": items,
        "host_tools": tree_fingerprint(out / "toolchain" / "bin"),
        "image_host": fingerprint(out / "toolchain" / IMAGE_HOST),
    }
    if reference is not None:
        differences = sorted(
            name for name in items.keys() | reference.keys()
            if name not in items or name not in reference or items[name] != reference[name]
        )
        if differences:
            raise ValueError("bootstrap differs from the retained run: " + ", ".join(differences) + "; a run retained before "
                             "the standard library's paths were remapped cannot match")
    path = out / "manifest.json"
    with path.open("x", encoding="utf-8", newline="\n") as file:
        json.dump(data, file, indent=2, sort_keys=True)
        file.write("\n")
    print(f"bootstrap manifest: {path}")
