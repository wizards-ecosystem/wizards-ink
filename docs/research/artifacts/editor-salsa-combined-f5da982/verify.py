"""Read-only packet integrity and optional fixed repository/Git reconstruction."""
import argparse
import gzip
import hashlib
import io
import json
from pathlib import Path, PurePosixPath
import subprocess
import tarfile

from joins import verify_records, verify_portfolio


def identity(raw):
    return {"bytes": len(raw), "sha256": hashlib.sha256(raw).hexdigest()}


def relative(name):
    path = PurePosixPath(name)
    assert name and not path.is_absolute() and ".." not in path.parts
    assert str(path) == name and "\\" not in name and ":" not in name
    return path


def checked(raw, expected):
    assert identity(raw) == expected, (identity(raw), expected)
    return raw


def load_packet(folder):
    inventory = json.loads((folder / "archive.json").read_bytes())
    actual = set()
    for path in folder.rglob("*"):
        assert not path.is_symlink(), path
        if path.is_file() and path != folder / "archive.json":
            actual.add(path.relative_to(folder).as_posix())
    assert actual == set(inventory["files"]), (actual - set(inventory["files"]), set(inventory["files"]) - actual)
    for name, expected in inventory["files"].items():
        checked((folder / relative(name)).read_bytes(), expected)
    raw_tar = gzip.decompress((folder / "records.tar.gz").read_bytes())
    checked(raw_tar, inventory["tar_raw"])
    records = {}
    with tarfile.open(fileobj=io.BytesIO(raw_tar), mode="r:") as archive:
        for member in archive.getmembers():
            relative(member.name)
            assert member.isfile() and member.name not in records, member.name
            assert member.name in inventory["members"], member.name
            raw = archive.extractfile(member).read()
            records[member.name] = checked(raw, inventory["members"][member.name]["raw"])
    assert set(records) == set(inventory["members"])
    assert set(records).isdisjoint(inventory["omitted"])
    return inventory, records


def git_blobs(repository, commit, names):
    names = sorted(set(names))
    for name in names:
        relative(name)
    requests = b"".join(f"{commit}:{name}\n".encode() for name in names)
    process = subprocess.run(["git", "cat-file", "--batch"], cwd=repository,
                             input=requests, stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=True)
    stream = io.BytesIO(process.stdout)
    result = {}
    for name in names:
        header = stream.readline().split()
        assert len(header) == 3 and header[1] == b"blob", (name, header)
        raw = stream.read(int(header[2]))
        assert len(raw) == int(header[2]) and stream.read(1) == b"\n"
        result[name] = raw
    assert not stream.read()
    return result


def component_sources(repository, inventory, composition):
    path = relative(inventory["references"]["components"]["path"])
    folder = repository / path.parent
    packet = json.loads((repository / path).read_bytes())
    actual = {p.relative_to(folder).as_posix() for p in folder.rglob("*") if p.is_file() and p != folder / "archive.json"}
    assert actual == set(packet["files"])
    for name, expected in packet["files"].items():
        checked((folder / relative(name)).read_bytes(), expected)
    originals = json.loads((folder / "originals.json").read_bytes())["logical_files"]
    result = {}
    for row in composition["bindings"]:
        prefix = "salsa/postimages/" if row["owner"] == "salsa" else "atomic-edits-revised/full-01/sources/"
        record = originals[prefix + row["path"]]
        raw = gzip.decompress((folder / relative(record["object"])).read_bytes())
        checked(raw, record["raw"])
        result[row["path"]] = checked(raw, row["after"])
    for name, logical in {
        "salsa": "reviews/salsa/review.json",
        "atomic": "reviews/atomic/review.json",
        "atomicOwnerManifest": "atomic-edits-revised/review-manifest.json",
    }.items():
        record = originals[logical]
        checked(gzip.decompress((folder / relative(record["object"])).read_bytes()), composition["reviews"][name])
    return result


def repository_checks(repository, inventory, records):
    external = {}
    for label, record in inventory["references"].items():
        external[label] = checked((repository / relative(record["path"])).read_bytes(), record["raw"])
    composition = json.loads(records["combined/source-composition.json"])
    base_map = composition["compilerInputsBefore"]
    base_names = [row["file"] for row in base_map["files"]]
    listing = subprocess.check_output(["git", "ls-tree", "-r", "--name-only", "-z", composition["base"]], cwd=repository)
    names = {name.decode() for name in listing.split(b"\0") if name}
    compiler_names = {name for name in names if name in {"Cargo.toml", "Cargo.lock", "rust-toolchain", "rust-toolchain.toml", "build.rs"}
                      or name.startswith(".cargo/") or name.startswith("crates/") and "target" not in PurePosixPath(name).parts}
    assert compiler_names == set(base_names)
    sources = git_blobs(repository, composition["base"], base_names)
    for row in base_map["files"]:
        assert identity(sources[row["file"]])["sha256"] == row["sha256"]
    for name, record in inventory["omitted"].items():
        if record["kind"] == "git-blob":
            assert record["commit"] == composition["base"]
            checked(sources[record["path"]], record["raw"])
        else:
            assert record["kind"] == "external-reference"
            checked(external[record["reference"]], record["raw"])
    for row in composition["bindings"]:
        if row["path"] in sources:
            assert identity(sources[row["path"]]) == row["before"]
        else:
            assert row["before"] is None
    sources.update(component_sources(repository, inventory, composition))
    assert set(sources) == {row["file"] for row in composition["compilerInputs"]["files"]}
    for row in composition["compilerInputs"]["files"]:
        assert identity(sources[row["file"]])["sha256"] == row["sha256"], row["file"]
    verify_portfolio(records, inventory, external, repository, git_blobs)
    return len(sources), len(external)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repository", type=Path, help="Verify fixed references and reconstruct the source from recorded Git plus component postimages.")
    args = parser.parse_args()
    inventory, records = load_packet(Path(__file__).resolve().parent)
    summary = verify_records(records, inventory)
    if args.repository is not None:
        sources, external = repository_checks(args.repository.resolve(), inventory, records)
        summary.update(reconstructedCompilerFiles=sources, fixedRepositoryReferences=external)
    else:
        summary["repositoryChecks"] = "not requested; external result bytes, component sources and Git blobs were not read"
    print(json.dumps({"status": "pass", "members": len(records), **summary}, indent=2))


if __name__ == "__main__":
    main()
