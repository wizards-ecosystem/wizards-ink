import argparse
import gzip
import hashlib
import io
import json
from pathlib import Path, PurePosixPath
import re
import subprocess
import tarfile

HERE = Path(__file__).resolve().parent

def ident(raw):
    return {"sha256": hashlib.sha256(raw).hexdigest(), "bytes": len(raw)}

def safe(name):
    path = PurePosixPath(name)
    assert name and not path.is_absolute() and str(path) == name
    assert all(part not in ("", ".", "..") for part in path.parts)
    assert "\\" not in name and ":" not in name
    return name

def json_bytes(raw):
    return json.loads(raw.decode("utf-8"))

def unpack(raw):
    files = {}
    with tarfile.open(fileobj=io.BytesIO(raw), mode="r:") as tar:
        for member in tar:
            name = safe(member.name)
            assert member.isfile() and name not in files
            assert member.mode == 0o644 and member.uid == member.gid == member.mtime == 0
            assert not member.uname and not member.gname and not member.pax_headers
            data = tar.extractfile(member).read()
            assert len(data) == member.size
            files[name] = data
    assert list(files) == sorted(files)
    return files

parser = argparse.ArgumentParser()
parser.add_argument("--repository", type=Path)
args = parser.parse_args()
manifest = json_bytes((HERE / "archive.json").read_bytes())
assert manifest["schema"] == 1
actual = set()
for path in HERE.rglob("*"):
    assert not path.is_symlink()
    if path.is_file():
        actual.add(path.relative_to(HERE).as_posix())
storage = manifest["storage"]
assert actual == {"archive.json", safe(storage["path"])} | set(manifest["supportFiles"])
for name, expected in manifest["supportFiles"].items():
    assert ident((HERE / safe(name)).read_bytes()) == expected
stored = (HERE / storage["path"]).read_bytes()
assert ident(stored) == {key: storage[key] for key in ("sha256", "bytes")}
assert stored[4:8] == b"\0\0\0\0"
tar_raw = gzip.decompress(stored)
assert ident(tar_raw) == storage["tar"]
members = unpack(tar_raw)
assert set(members) == set(manifest["members"])
for name, expected in manifest["members"].items():
    assert ident(members[name]) == expected

packets = {}
archives = {}
locations = {}
for packet_name, expected in manifest["packets"].items():
    prefix = "packets/" + safe(packet_name) + "/"
    files = {name[len(prefix):]: raw for name, raw in members.items() if name.startswith(prefix)}
    assert ident(files["packet.json"]) == expected["manifest"]
    packet = json_bytes(files["packet.json"])
    assert set(files) == set(packet["files"]) | {"packet.json"}
    assert len(files) == expected["filesIncludingManifest"]
    assert sum(map(len, files.values())) == expected["rawBytes"]
    for name, row in packet["files"].items():
        assert ident(files[safe(name)]) == row
    packets[packet_name] = files
    for name, row in json_bytes(files["retained.json"]).items():
        raw = files[safe(row["storage"])]
        assert ident(raw) == row["stored"] and raw[4:8] == b"\0\0\0\0"
        assert ident(gzip.decompress(raw)) == {key: row[key] for key in ("sha256", "bytes")}
    for archive, record in json_bytes(files["archive-inputs.json"]).items():
        if archive in archives:
            assert archives[archive]["physical"] == record["physical"]
            assert archives[archive]["allPhysicalFilesCommittedAtAuditHead"] == record["allPhysicalFilesCommittedAtAuditHead"]
        else:
            archives[archive] = record
        prefix = "docs/research/artifacts/" + safe(archive) + "/"
        for name, row in record["physical"].items():
            location = prefix + safe(name)
            assert location not in locations or locations[location] == row
            locations[location] = row
        for name, row in record["decoded"].items():
            path = name.split("#", 1)[0]
            location = prefix + name if path in record["physical"] else prefix + "records.tar.gz#" + name
            assert location not in locations or locations[location] == row
            locations[location] = row
assert set(members) == {"packets/" + packet + "/" + name for packet, files in packets.items() for name in files}
for files in packets.values():
    for sha, matches in json_bytes(files["content-index.json"]).items():
        for match in matches:
            location = match["location"]
            if "/archive.json#files/" not in location:
                continue
            prefix, logical = location.split("/archive.json#files/", 1)
            archive = prefix.split("/")[-1]
            record = archives[archive]
            if archive == "inference-patterns-056b71c":
                expected = record["decoded"][logical]
            else:
                assert archive == "inference-probes-d77e508" and logical in record["physical"]
                candidates = [row for row in record["decoded"].values() if row["sha256"] == sha]
                assert candidates and all(row == candidates[0] for row in candidates)
                expected = candidates[0]
            assert expected["sha256"] == sha
            assert location not in locations or locations[location] == expected
            locations[location] = expected

def packet_json(suffix, name):
    names = [p for p in packets if p.startswith("prelaunch-" + suffix + "-evidence-disposition-")]
    assert len(names) == 1
    return json_bytes(packets[names[0]][name])

join_count = retained_count = 0
for packet_name, files in packets.items():
    original = json_bytes(files["original-inventory.json"])
    retained = json_bytes(files["retained.json"])
    retained_count += len(retained)
    if "disposition.json" in files:
        dispositions = json_bytes(files["disposition.json"])
    elif "scoped-inventory.json" in files:
        dispositions = {name: row["files"] for name, row in json_bytes(files["scoped-inventory.json"]).items()}
    else:
        dispositions = {name: row["files"] for name, row in json_bytes(files["dispositions.json"]).items()}
    for tree, paths in dispositions.items():
        for name, row in paths.items():
            expected = original[tree]["files"][name]
            if row["disposition"] in ("exact archived bytes", "exact-durable-bytes", "exact-archive-bytes"):
                identity = {key: expected[key] for key in ("sha256", "bytes")}
                assert row["matches"]
                for match in row["matches"]:
                    assert locations[match["location"]] == identity
                    if match["committedAt"]:
                        assert match["committedAt"] == manifest["historicalGitAnchor"]
                        archive = match["location"].split("/")[3]
                        assert archives[archive]["allPhysicalFilesCommittedAtAuditHead"]
                join_count += 1
    for name, entry in retained.items():
        tree, path = name.split("/", 1)
        if tree in original and path in original[tree]["files"]:
            assert {key: original[tree]["files"][path][key] for key in ("sha256", "bytes")} == {key: entry[key] for key in ("sha256", "bytes")}
    packet = json_bytes(files["packet.json"])
    for prior, digest in packet.get("priorFrozenPackets", {}).items():
        assert ident(packets[prior]["packet.json"])["sha256"] == digest
    if "priorFrozenPacketSha256" in packet:
        assert any(ident(values["packet.json"])["sha256"] == packet["priorFrozenPacketSha256"] for values in packets.values())
assert join_count == 1418 and retained_count == 71

owner = packet_json("owner", "build-output-inventory-identity.json")
owner_files = next(files for name, files in packets.items() if name.startswith("prelaunch-owner-"))
for name, raw_key, stored_key in [("build-output-inventory.json.gz", "raw", "stored"), ("advisory-source-map.json.gz", "sourceMapRaw", "sourceMapStored")]:
    row = owner if name.startswith("build") else json_bytes(owner_files["external-cache.json"])
    stored = owner_files[name]
    assert ident(stored) == row[stored_key]
    assert ident(gzip.decompress(stored)) == row[raw_key]

git_joins = packet_json("oracle", "git-reconstructions.json")
oracle_original = packet_json("oracle", "original-inventory.json")
for name, join in git_joins.items():
    tree, path = name.split("/", 1)
    assert join["reconstructed"] == {key: oracle_original[tree]["files"][path][key] for key in ("sha256", "bytes")}
ignored_joins = packet_json("ignored", "joins.json")
consolidation = "docs/research/artifacts/prelaunch-consolidation-7ae3565/records.tar.gz#"
assert locations[consolidation + ignored_joins["phase1TrackedDelta"]["archiveMember"]] == ignored_joins["phase1TrackedDelta"]["raw"]
assert locations[consolidation + ignored_joins["tyIsolatedPatch"]["archiveMember"] + "#gunzip"] == ignored_joins["tyIsolatedPatch"]["raw"]

external_files = 0
if args.repository:
    repository = args.repository.resolve(strict=True)
    def git(*argv):
        return subprocess.check_output(["git", *argv], cwd=repository)
    def source(commit, path):
        assert re.fullmatch(r"[0-9a-f]{40}", commit)
        return git("show", commit + ":" + safe(path))
    external_raw = {}
    for archive, record in archives.items():
        prefix = "docs/research/artifacts/" + archive + "/"
        if record["allPhysicalFilesCommittedAtAuditHead"]:
            listed = git("ls-tree", "-rz", "--name-only", manifest["historicalGitAnchor"], "--", prefix)
            assert {name.decode()[len(prefix):] for name in listed.split(b"\0") if name} == set(record["physical"])
        else:
            directory = repository / prefix
            assert {p.relative_to(directory).as_posix() for p in directory.rglob("*") if p.is_file()} == set(record["physical"])
        for name, expected in record["physical"].items():
            path = prefix + name
            raw = source(manifest["historicalGitAnchor"], path) if record["allPhysicalFilesCommittedAtAuditHead"] else (repository / safe(path)).read_bytes()
            assert ident(raw) == expected
            external_raw[path] = raw
            external_files += 1
            if raw.startswith(b"\x1f\x8b"):
                decoded = ident(gzip.decompress(raw))
                if path + "#gunzip" in locations:
                    assert decoded == locations[path + "#gunzip"]
            if name == "records.tar.gz":
                with tarfile.open(fileobj=io.BytesIO(raw), mode="r:gz") as tar:
                    seen = set()
                    for member in tar:
                        safe(member.name)
                        assert member.isfile() and member.name not in seen
                        seen.add(member.name)
                        data = tar.extractfile(member).read()
                        location = path + "#" + member.name
                        assert ident(data) == locations[location]
                        if data.startswith(b"\x1f\x8b") and location + "#gunzip" in locations:
                            assert ident(gzip.decompress(data)) == locations[location + "#gunzip"]
    for archive in ("inference-patterns-056b71c", "inference-probes-d77e508"):
        prefix = "docs/research/artifacts/" + archive + "/"
        record = json_bytes(external_raw[prefix + "archive.json"])
        for name, row in record["files"].items():
            raw = external_raw[prefix + row.get("storage", name)]
            decoded = gzip.decompress(raw) if row["encoding"] == "gzip" else raw
            assert ident(decoded) == locations[prefix + "archive.json#files/" + name]
    for join in git_joins.values():
        raw = source(join["commit"], join["path"])
        assert ident(raw) == join["gitBytes"]
        assert hashlib.sha1(b"blob " + str(len(raw)).encode() + b"\0" + raw).hexdigest() == join["blob"]
        if "mutation" in join:
            change = join["mutation"]
            patch = external_raw[change["patch"]]
            assert ident(patch) == change["identity"]
            before, after = change["before"].encode(), change["after"].encode()
            assert patch.count(b"-" + before) == patch.count(b"+" + after) == raw.count(before) == 1
            raw = raw.replace(before, after)
        if "newlineTransform" in join:
            assert b"\r" not in raw
            raw = raw.replace(b"\n", b"\r\n")
        assert ident(raw) == join["reconstructed"]
    deleted = ignored_joins["phase1TrackedDelta"]["deletedSource"]
    assert ident(source(deleted["base"], deleted["path"])) == {key: deleted[key] for key in ("sha256", "bytes")}
    command = ignored_joins["tyIsolatedPatch"]["reconstruction"]
    assert command[:3] == ["git", "diff", "--binary"] and len(command) == 5
    assert all(re.fullmatch(r"[0-9a-f]{40}", item) for item in command[3:])
    assert ident(git("diff", "--binary", *command[3:])) == ignored_joins["tyIsolatedPatch"]["raw"]
    named_sources = [(row["commit"], row["tree"]) for row in ignored_joins["sourceCommits"].values()]
    owners = packet_json("owner", "source-joins.json")
    named_sources.extend((row["head"], row["tree"]) for row in owners.values())
    named_sources.extend((row["base"], row["baseTree"]) for row in packet_json("oracle", "source-boundaries.json").values())
    for commit, expected_tree in named_sources:
        assert re.fullmatch(r"[0-9a-f]{40}", commit)
        assert git("rev-parse", commit + "^{tree}").decode().strip() == expected_tree
    for owner in owners.values():
        for entry in owner.get("overlay", {}).values():
            assert ident(external_raw[entry["archive"]]) == {key: entry[key] for key in ("sha256", "bytes")}
    for entry in packet_json("oracle", "derived-products.json").values():
        if "gitCommit" in entry:
            assert ident(source(entry["gitCommit"], entry["recordPath"])) == entry["recordIdentity"]
            for path, row in entry["sourceJoins"].items():
                assert ident(source(entry["gitCommit"], path)) == {key: row[key] for key in ("sha256", "bytes")}
print(json.dumps({"verified": True, "packets": len(packets), "rawPacketFiles": len(members), "preservedArchiveJoins": join_count, "retainedOriginalPaths": retained_count, "externalReferenceBytesRechecked": bool(args.repository), "externalPhysicalFiles": external_files, "originalFoldersOrHelpersUsed": False}))
