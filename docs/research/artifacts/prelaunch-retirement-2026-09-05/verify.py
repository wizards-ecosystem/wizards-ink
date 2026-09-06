import argparse
from functools import cache
import gzip
import hashlib
import io
import json
import os
from pathlib import Path, PurePosixPath
import re
import subprocess
import tarfile


HERE = Path(__file__).resolve().parent


def require(condition, message):
    if not condition:
        raise ValueError(message)


def identity(raw):
    return {"bytes": len(raw), "sha256": hashlib.sha256(raw).hexdigest()}


def safe(name):
    path = PurePosixPath(name)
    require(name and not path.is_absolute() and str(path) == name, "Noncanonical member path")
    require("\\" not in name and ":" not in name and all(p not in {"", ".", ".."} for p in path.parts), "Unsafe member path")
    return name


def unpack(raw):
    files = {}
    with tarfile.open(fileobj=io.BytesIO(raw), mode="r:") as tar:
        for member in tar:
            name = safe(member.name)
            require(member.isfile() and name not in files, "Duplicate or nonregular tar member")
            require(member.mode == 0o644 and member.uid == member.gid == member.mtime == 0, "Unexpected tar metadata")
            require(not member.uname and not member.gname and not member.pax_headers, "Unexpected tar ownership/extensions")
            files[name] = tar.extractfile(member).read()
            require(len(files[name]) == member.size, "Truncated tar member")
    require(list(files) == sorted(files), "Unsorted tar members")
    return files


def reconstruct(base, patch, path):
    header = f"diff --git a/{path} b/{path}\n".encode()
    sections = [b"diff --git " + part for part in patch.split(b"diff --git ")[1:]]
    selected = [part for part in sections if part.startswith(header)]
    require(len(selected) == 1, "Expected one exact text patch section")
    lines, original = selected[0].splitlines(keepends=True), base.splitlines(keepends=True)
    output, cursor, i, hunks = [], 0, 0, 0
    while i < len(lines):
        match = re.match(rb"@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@", lines[i])
        if not match:
            i += 1
            continue
        start = int(match[1]) - 1
        require(start >= cursor, "Overlapping text hunks")
        output.extend(original[cursor:start])
        cursor, consumed, produced = start, 0, 0
        i += 1
        while i < len(lines) and not lines[i].startswith(b"@@ "):
            prefix, value = lines[i][:1], lines[i][1:]
            require(prefix in {b" ", b"-", b"+"}, "Unsupported text hunk line")
            if prefix in {b" ", b"-"}:
                require(cursor < len(original) and original[cursor] == value, "Text hunk context mismatch")
                cursor += 1
                consumed += 1
            if prefix in {b" ", b"+"}:
                output.append(value)
                produced += 1
            i += 1
        require((consumed, produced) == (int(match[2] or b"1"), int(match[4] or b"1")), "Text hunk count mismatch")
        hunks += 1
    require(hunks > 0, "Missing text hunks")
    output.extend(original[cursor:])
    return b"".join(output)


class GitReader:
    def __init__(self, repository, anchor):
        self.repository, self.anchor = repository, anchor
        self.environment = dict(os.environ, GIT_OPTIONAL_LOCKS="0")
        self.process = subprocess.Popen(["git", "-C", str(repository), "cat-file", "--batch"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, env=self.environment)

    def command(self, *args):
        return subprocess.check_output(["git", "-C", str(self.repository), *args], env=self.environment)

    @cache
    def tree(self, commit):
        require(re.fullmatch(r"[0-9a-f]{40}", commit), "Invalid historical commit")
        self.command("merge-base", "--is-ancestor", commit, self.anchor)
        result = {}
        for record in self.command("ls-tree", "-rz", commit).split(b"\0"):
            if record:
                metadata, name = record.split(b"\t", 1)
                mode, kind, oid = metadata.decode().split()
                if kind == "blob":
                    result[name.decode()] = oid
        return result

    @cache
    def blob(self, oid):
        require(re.fullmatch(r"[0-9a-f]{40}", oid), "Invalid Git blob identity")
        self.process.stdin.write((oid + "\n").encode())
        self.process.stdin.flush()
        actual, kind, size = self.process.stdout.readline().decode().split()
        require(actual == oid and kind == "blob", "Unexpected Git object")
        data = self.process.stdout.read(int(size))
        require(self.process.stdout.read(1) == b"\n" and len(data) == int(size), "Truncated Git blob")
        return data

    def source(self, commit, path, expected_oid=None):
        oid = self.tree(commit)[safe(path)]
        require(expected_oid is None or oid == expected_oid, "Git path/blob join mismatch")
        return self.blob(oid)

    @cache
    def decoded(self, oid, steps):
        if not steps:
            return self.blob(oid)
        data = self.decoded(oid, steps[:-1])
        kind, name = steps[-1]
        if kind == "gzip":
            return gzip.decompress(data)
        require(kind == "tar", "Unsupported decoding step")
        with tarfile.open(fileobj=io.BytesIO(data), mode="r:") as tar:
            members = [m for m in tar if m.name == safe(name)]
            require(len(members) == 1 and members[0].isfile(), "Missing/duplicate external tar member")
            return tar.extractfile(members[0]).read()

    def retained(self, source):
        self.source(source["commit"], source["path"], source["gitBlob"])
        steps = tuple(("gzip", "") if s == "gzip" else ("tar", s["tarMember"]) for s in source.get("decoding", []))
        return self.decoded(source["gitBlob"], steps)

    def close(self):
        self.process.stdin.close()
        require(self.process.wait() == 0, "Git reader failed")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--repository", type=Path)
    args = parser.parse_args()
    manifest = json.loads((HERE / "archive.json").read_bytes())
    require(manifest["schemaVersion"] == 1, "Unknown archive schema")
    physical = set()
    for path in HERE.iterdir():
        require(path.is_file() and not path.is_symlink(), "Unexpected directory or link in archive")
        physical.add(path.name)
    storage = manifest["storage"]
    require(physical == {"archive.json", safe(storage["path"])} | set(manifest["supportFiles"]), "Outer file set mismatch")
    for name, expected in manifest["supportFiles"].items():
        require(identity((HERE / safe(name)).read_bytes()) == expected, "Support file hash mismatch")
    compressed = (HERE / storage["path"]).read_bytes()
    require(identity(compressed) == storage["stored"] and compressed[4:8] == b"\0\0\0\0", "Storage hash/timestamp mismatch")
    tar_raw = gzip.decompress(compressed)
    require(identity(tar_raw) == storage["tar"], "Raw tar identity mismatch")
    files = unpack(tar_raw)
    require(set(files) == set(manifest["members"]), "Payload file set mismatch")
    for name, expected in manifest["members"].items():
        require(identity(files[safe(name)]) == expected, "Payload identity mismatch")
    require(len(files) == 25 and sum(map(len, files.values())) == manifest["rawPayloadBytes"], "Payload totals mismatch")

    audit_files = {name[6:]: raw for name, raw in files.items() if name.startswith("audit/")}
    packet = json.loads(audit_files["final-packet.json"])
    require(len(audit_files) == 14 and set(audit_files) == set(packet["files"]) | {"final-packet.json"}, "Final audit packet file set mismatch")
    require(identity(audit_files["final-packet.json"]) == manifest["auditPacket"]["manifestIdentity"], "Audit manifest join mismatch")
    for name, expected in packet["files"].items():
        require(identity(audit_files[safe(name)]) == expected, "Final audit member mismatch")
    original = json.loads(audit_files["packet.json"])
    relocation = json.loads(audit_files["initial-packet-readback.json"])
    require(relocation["passed"] and len(relocation["files"]) == len(original["files"]), "Initial packet readback mismatch")
    for name, expected in original["files"].items():
        relocated = "initial-README.md" if name == "README.md" else name
        require(identity(audit_files[relocated]) == expected, "Initial audit member mismatch")
        require(any(row["originalPath"] == name and row["currentPath"] == relocated and {k: row[k] for k in ("bytes", "sha256")} == expected for row in relocation["files"]), "Initial README relocation mismatch")

    final = json.loads(audit_files["final-audit.json"])
    uncovered = json.loads(audit_files["final-uncovered.json"])
    require(final["anchor"] == manifest["historicalGitAnchor"] and len(final["worktrees"]) == 18, "Audit scope mismatch")
    require(len(uncovered) == len(manifest["contractOriginals"]) == 11, "Uncovered original count mismatch")
    for row, retained in zip(uncovered, manifest["contractOriginals"]):
        require(row["worktree"] == "wizards-ink-g027-contract" and retained["path"] == row["path"], "Original path mismatch")
        expected = {k: row[k] for k in ("bytes", "sha256")}
        require(retained["identity"] == expected and identity(files[safe(retained["member"])]) == expected, "Original retention join mismatch")
    require(set(files) == {"audit/" + name for name in audit_files} | {r["member"] for r in manifest["contractOriginals"]}, "Unjoined payload member")

    counts = {"direct": 0, "reconstructed": 0, "indexPatches": 0}
    if args.repository:
        reader = GitReader(args.repository.resolve(strict=True), manifest["historicalGitAnchor"])
        try:
            for worktree in final["worktrees"]:
                reader.tree(worktree["before"]["head"])
                for row in worktree["records"]:
                    kind = row["disposition"]
                    expected = {k: row[k] for k in ("bytes", "sha256")}
                    if kind == "covered-exact-bytes":
                        require(identity(reader.retained(row["retainedAt"])) == expected, "External retained byte mismatch")
                        counts["direct"] += 1
                    elif kind == "covered-exact-patch-reconstruction":
                        join = row["retainedAt"]
                        base = reader.source(join["baseCommit"], join["path"])
                        patch = reader.retained(join["patchSource"]) if "patchSource" in join else reader.source(join["patchCommit"], join["patchPath"])
                        require(identity(patch) == join["patchIdentity"], "Reconstruction patch mismatch")
                        require(identity(reconstruct(base, patch, join["path"])) == expected, "Reconstructed source mismatch")
                        counts["reconstructed"] += 1
                    elif kind == "generated-review-index":
                        join = row["retainedPatch"]
                        require(identity(reader.retained(join["source"])) == join["identity"], "Retained index patch mismatch")
                        reader.tree(join["baseCommit"])
                        counts["indexPatches"] += 1
            require(counts == {"direct": 1746, "reconstructed": 5, "indexPatches": 2}, "External join population mismatch")
        finally:
            reader.close()
    print(json.dumps({"verified": True, "payloadFiles": len(files), "auditPacketFiles": len(audit_files), "retainedContractOriginals": len(uncovered), "externalReferenceBytesRechecked": bool(args.repository), "externalJoins": counts, "originalWorktreesOrHelpersUsed": False, "retirementPerformed": False}))


if __name__ == "__main__":
    main()
