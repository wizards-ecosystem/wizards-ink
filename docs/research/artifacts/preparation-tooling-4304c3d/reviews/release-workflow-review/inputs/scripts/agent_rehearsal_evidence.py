import hashlib
import json
import re
import stat
import subprocess
from pathlib import Path

from package_release import package
from release_version import parse_version


COMMIT = re.compile(r"[0-9a-f]{40}\Z")
SHA256 = re.compile(r"[0-9a-f]{64}\Z")


def require(condition: bool, message: str) -> None:
    if not condition:
        raise ValueError(message)


def unique_object(pairs: list) -> dict:
    result = {}
    for key, value in pairs:
        require(key not in result, f"duplicate JSON key: {key}")
        result[key] = value
    return result


def read_json(path: Path) -> dict:
    value = json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=unique_object)
    require(isinstance(value, dict), f"JSON object required: {path.name}")
    return value


def digest(path: Path) -> str:
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def relative_path(value: str) -> str:
    require(isinstance(value, str) and bool(value), "missing evidence path")
    for part in value.split("/"):
        require(
            re.fullmatch(r"[A-Za-z0-9_.-]+", part) is not None
            and part not in {".", ".."}
            and not part.endswith(".")
            and re.fullmatch(r"(?i:con|prn|aux|nul|com[0-9]|lpt[0-9])", part.split(".")[0]) is None,
            f"unsafe evidence path: {value}",
        )
    return value


def distinct_paths(paths) -> None:
    spellings = {}
    for value in paths:
        relative_path(value)
        parts = value.split("/")
        for length in range(1, len(parts) + 1):
            prefix = "/".join(parts[:length])
            folded = prefix.casefold()
            require(spellings.get(folded, prefix) == prefix, f"aliased evidence path: {value}")
            spellings[folded] = prefix


class Evidence:
    def __init__(self, root: Path, manifest: dict):
        require(isinstance(manifest, dict) and bool(manifest), "missing evidence manifest")
        require(not root.is_symlink() and not root.is_junction(), "linked evidence root")
        distinct_paths(manifest)
        actual = set()
        for path in root.rglob("*"):
            mode = path.lstat().st_mode
            require(not path.is_junction() and (stat.S_ISDIR(mode) or stat.S_ISREG(mode)), "non-regular evidence input")
            if stat.S_ISREG(mode):
                actual.add(path.relative_to(root).as_posix())
        require(actual == set(manifest) | {"record.json"}, "evidence manifest does not cover exactly the retained files")
        require("record.json" not in manifest, "record cannot hash itself")
        for name, sha in manifest.items():
            require(isinstance(sha, str) and SHA256.fullmatch(sha), f"invalid evidence digest: {name}")
            require(digest(root / name) == sha, f"evidence digest mismatch: {name}")
        self.root = root
        self.manifest = manifest
        self.used = set()
        self.owners = {}

    def use(self, value: str, owner: str | None = None, nonempty: bool = False) -> str:
        name = relative_path(value)
        require(name in self.manifest, f"unlisted evidence file: {name}")
        if owner is not None:
            require(name not in self.used, f"reused retained evidence file: {name}")
            self.owners[name] = owner
        else:
            require(name not in self.owners, f"reused retained evidence file: {name}")
        if nonempty:
            require((self.root / name).stat().st_size > 0, f"empty evidence file: {name}")
        self.used.add(name)
        return self.manifest[name]

    def json(self, value: str, owner: str) -> dict:
        self.use(value, owner, nonempty=True)
        return read_json(self.root / value)

    def complete(self) -> None:
        require(self.used == set(self.manifest), "unreferenced evidence payload")


def git(repository: Path, *arguments: str) -> bytes:
    return subprocess.run(
        ["git", "-C", str(repository), *arguments], check=True, stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    ).stdout


def extract_evidence(repository: Path, commit: str, version: str, destination: Path) -> Path:
    require(isinstance(commit, str) and COMMIT.fullmatch(commit), "evidence commit must be a full lowercase SHA")
    parse_version(version)
    require(git(repository, "cat-file", "-t", commit).strip() == b"commit", "evidence SHA does not identify a commit")
    prefix = f"evals/agents/retained/v{version}/"
    entries = git(repository, "ls-tree", "-r", "-z", commit, "--", prefix).split(b"\0")
    blobs = []
    for entry in filter(None, entries):
        metadata, encoded_path = entry.split(b"\t", 1)
        mode, kind, object_id = metadata.decode("ascii").split()
        require(mode in {"100644", "100755"} and kind == "blob", "retained tree contains a non-regular blob")
        path = encoded_path.decode("utf-8")
        require(path.startswith(prefix), "unexpected retained tree prefix")
        blobs.append((relative_path(path[len(prefix):]), object_id))
    require(any(name == "record.json" for name, _ in blobs), "retained release record is missing")
    distinct_paths(name for name, _ in blobs)
    destination.mkdir(parents=True, exist_ok=False)
    for name, object_id in blobs:
        target = destination / name
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(git(repository, "cat-file", "blob", object_id))
        target.chmod(0o644)
    return destination / "record.json"


def archive_digest(root: Path, output: Path) -> str:
    package(root, output, "tar.gz")
    return digest(output)
