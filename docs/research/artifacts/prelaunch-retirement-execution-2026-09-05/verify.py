import argparse
import hashlib
import io
import json
from pathlib import Path, PurePosixPath, PureWindowsPath
import subprocess
import tarfile
from datetime import datetime


ANCHOR = "1cfabc219910fc4018c60b3183c3614e3ea57eeb"
CHECKPOINT = "bba403ba818f27cb7bbb2623b2a74314b608fd92"
DEPENDENCY = "dcf65dcbad020eeed1442335d6f117dc6b8fac22"
REMOTE_MAIN = "360f0a11e18fb5a352e7384eff95f5c45f9eb083"
AUDIT_SHA = "8a71589ad92a769bc24200bb33fd41fa96a3762e387da9f348465f869b303ed2"
INPUT_SHA = "4a963e77487e07260925ef9abf6514c2641b718cba071bae3f9887d56ac1b5f1"
OWNER_SHA = "4eda08e6ea424fa29916b9b86d4d5f1d8125eb9f28916e03df573d81dc31e67f"
BASE = "docs/research/artifacts/"
RETIREMENT = BASE + "prelaunch-retirement-2026-09-05/"
REFS = BASE + "prelaunch-ref-retirement-2026-09-05/"
MAIN = PureWindowsPath("C:/Users/isaac/Documents/wizards-ink")
ACTIVE = PureWindowsPath("C:/Users/isaac/Documents/wizards-ink-g027-runtime")
REPOSITORY = {"isPrivate": True, "nameWithOwner": "wizards-ecosystem/wizards-ink"}
OUTER = {".gitattributes", "README.md", "verify.py", "frozen-originals.json",
         "assembly-readback.json", "archive.json", "records.tar.gz"}
REFERENCE_SOURCES = {
    "references/retirement-manifest.json": (RETIREMENT + "archive.json", None),
    "references/final-audit.json": (RETIREMENT + "records.tar.gz", "audit/final-audit.json"),
    "references/ref-manifest.json": (REFS + "archive.json", None),
    "references/ref-disposition.json": (REFS + "records.tar.gz", "refs/disposition.json"),
    "references/compiler-inputs.json": (REFS + "records.tar.gz", "gate/attempt-01/compiler-inputs.json"),
}


def require(condition, label):
    if not condition:
        raise ValueError(label)


def identity(data):
    return {"bytes": len(data), "sha256": hashlib.sha256(data).hexdigest()}


def decode(data):
    def unique(pairs):
        result = {}
        for key, value in pairs:
            require(key not in result, "duplicate JSON key: " + key)
            result[key] = value
        return result
    return json.loads(data, object_pairs_hook=unique)


def unpack(data):
    result = {}
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as archive:
        for entry in archive:
            path = PurePosixPath(entry.name)
            require(entry.isfile() and not entry.issym() and not entry.islnk(), "regular tar members only")
            require(not path.is_absolute() and ".." not in path.parts and "\\" not in entry.name,
                    "invalid tar member name")
            require(entry.name not in result, "duplicate tar member")
            result[entry.name] = archive.extractfile(entry).read()
    return result


def keyed(rows, key):
    result = {row[key]: row for row in rows}
    require(len(result) == len(rows), "duplicate " + key)
    return result


def moment(value):
    parsed = datetime.fromisoformat(value)
    require(parsed.tzinfo is not None, "timestamp must carry timezone")
    return parsed


def record_map(rows):
    return {name: {k: row[k] for k in ("kind", "status", "bytes", "sha256") if k in row}
            for name, row in keyed(rows, "path").items()}


def cache_map(rows):
    return {name: {k: row[k] for k in ("kind", "gitHead", "status") if k in row}
            for name, row in keyed(rows, "path").items()}


def verify_preflight(observed, historical, head, contract):
    require(observed["passed"] is True and observed["currentPreparationHead"] == head,
            "preflight result/head")
    require(observed["auditSha256"] == AUDIT_SHA, "preflight audit identity")
    require(observed["folder"] == historical["folder"], "preflight folder")
    require(PureWindowsPath(observed["path"]) == PureWindowsPath(historical["path"]), "preflight path")
    require(observed["before"] == observed["after"] == historical["before"] == historical["after"]
            == historical["finalState"], "preflight stable state")
    require(historical["stateStable"] and historical["headIsAnchorAncestor"], "historical stable ancestry")
    require(not historical["anomalies"] and not historical["finalContentReadbackMismatches"], "historical anomalies")
    require(observed["maskedTrackedPaths"] == historical["maskedTrackedPaths"] == [], "masked paths")
    require(record_map(observed["records"]) == record_map(historical["records"]), "preflight record identities")
    require(observed["deletedTrackedPaths"] == historical["deletedTrackedPaths"], "deleted path scope")
    require(cache_map(observed["cacheExclusions"]) == cache_map(historical["cacheExclusions"]), "cache/advisory scope")
    require(observed["recordDifferences"] == {"new": [], "missing": [], "changed": []}, "preflight differences")
    require(observed["originalAuditEligibility"] == historical["removalEligibleByThisAudit"], "historical eligibility")
    uncovered = {r["path"]: r for r in historical["records"] if r["disposition"] == "uncovered-exact-bytes"}
    require(set(observed["originalUncoveredRecords"]) == set(uncovered), "historical uncovered labels")
    for name, row in uncovered.items():
        require(historical["folder"] == "wizards-ink-g027-contract", "unexpected uncovered origin")
        require(contract[name]["identity"] == {k: row[k] for k in ("bytes", "sha256")}, "contract retention join")
    require(moment(observed["startedUtc"]) <= moment(observed["finishedUtc"]), "preflight chronology")


def verify_records(payload):
    get = lambda name: decode(payload[name])
    audit = get("references/final-audit.json")
    disposition = get("references/ref-disposition.json")
    retirement = get("references/retirement-manifest.json")
    ref_manifest = get("references/ref-manifest.json")
    require(identity(payload["references/final-audit.json"]) == {"bytes": 1256751, "sha256": AUDIT_SHA}, "frozen audit")
    for member, manifest, original in [
        ("references/final-audit.json", retirement, "audit/final-audit.json"),
        ("references/ref-disposition.json", ref_manifest, "refs/disposition.json"),
        ("references/compiler-inputs.json", ref_manifest, "gate/attempt-01/compiler-inputs.json"),
    ]:
        require(identity(payload[member]) == manifest["members"][original], "predecessor member join")
    require(audit["anchor"] == disposition["anchor"] == ANCHOR, "historical anchors")
    worktrees = keyed(audit["worktrees"], "folder")
    require(len(worktrees) == 18, "18 audited worktrees")
    protected = {MAIN, ACTIVE}
    require({PureWindowsPath(p) for p in audit["protectedWorktrees"]} == protected, "audit protected scope")
    contract = keyed(retirement["contractOriginals"], "path")
    require(len(contract) == 11, "11 contract originals")
    for folder, row in worktrees.items():
        old_path = PureWindowsPath(row["path"])
        require(old_path.parent == MAIN.parent and old_path.name == folder and old_path not in protected,
                "obsolete path lexical scope")
    dry = get("execution/dry-run-01/readback.json")
    require(dry["passed"] is True and dry["dryRun"] is True, "dry-run result")
    require(dry["audit"] == identity(payload["references/final-audit.json"]), "dry-run audit")
    require(dry["script"] == identity(payload["execution/preflight.py"]), "dry-run helper identity")
    dry_rows = keyed(dry["worktrees"], "folder")
    require(set(dry_rows) == set(worktrees), "dry-run coverage")
    for folder, row in dry_rows.items():
        verify_preflight(row, worktrees[folder], ANCHOR, contract)
        require(moment(dry["startedUtc"]) <= moment(row["startedUtc"]) <= moment(row["finishedUtc"])
                <= moment(dry["finishedUtc"]), "dry-run chronology")
    removal = get("execution/removal-01/readback.json")
    require(removal["complete"] is True and removal["retentionHead"] == CHECKPOINT
            and removal["privateRemoteRetentionVerified"] is True, "removal completion")
    require({PureWindowsPath(p) for p in removal["protected"]} == protected, "removal protection")
    removed = {PureWindowsPath(row["path"]).name: row for row in removal["removed"]}
    require(len(removal["removed"]) == len(removed) == 18 and set(removed) == set(worktrees), "removal coverage")
    last_finished = moment(removal["startedUtc"])
    for record in removal["removed"]:
        folder = PureWindowsPath(record["path"]).name
        member = "execution/removal-01/" + folder + ".json"
        observed = get(member)
        verify_preflight(observed, worktrees[folder], CHECKPOINT, contract)
        require(record["preflightSha256"] == identity(payload[member])["sha256"], "removal preflight identity")
        require(record["exitCode"] == 0 and record["folderAbsent"] is True, "recorded removal result")
        require(record["path"] == observed["path"], "recorded removal path")
        require(record["command"] == ["git", "-C", str(MAIN), "worktree", "remove", "--force", "--", record["path"]],
                "recorded removal command scope")
        require(last_finished <= moment(observed["startedUtc"]) <= moment(observed["finishedUtc"])
                <= moment(record["finishedUtc"]) <= moment(removal["finishedUtc"]), "removal chronology")
        last_finished = moment(record["finishedUtc"])
    registered = []
    for block in removal["registeredWorktrees"].strip().split("\n\n"):
        fields = dict(line.split(" ", 1) for line in block.splitlines())
        registered.append((PureWindowsPath(fields["worktree"]), fields["HEAD"], fields["branch"]))
    require(set(registered) == {(MAIN, CHECKPOINT, "refs/heads/main"),
                               (ACTIVE, CHECKPOINT, "refs/heads/codex/g027-runtime")} and len(registered) == 2,
            "registered protected worktrees")
    refs = get("execution/refs-01/readback.json")
    interrupted = get("execution/refs-01/interrupted-readback.json")
    require(interrupted["complete"] is False and refs["complete"] is True, "preserved interruption/completion")
    require(all(refs[k] == v for k, v in interrupted.items() if k != "complete"), "interrupted record continuity")
    require(refs["retentionHead"] == CHECKPOINT and refs["localBranchesDeleted"] is True, "ref completion")
    require(refs["localBranches"] == disposition["localBranchesToRetire"] and len(refs["localBranches"]) == 15,
            "15 local ref joins")
    remote = disposition["remoteComponentBranchesToRetire"] + [{
        "ref": "refs/heads/" + disposition["pr6"]["headRefName"],
        "expectedHead": disposition["pr6"]["remoteExpectedHead"]}]
    require(refs["remoteBranches"] == remote and len(remote) == 7, "7 remote ref joins")
    remote_after = {"refs/heads/main": REMOTE_MAIN, "refs/heads/prelaunch-foundation": CHECKPOINT}
    require(refs["beforeRemoteHeads"] == remote_after | {r["ref"]: r["expectedHead"] for r in remote}, "before remote mapping")
    require(refs["afterRemoteHeads"] == remote_after, "preserved remote refs")
    require(refs["remainingLocalBranches"] == {"refs/heads/main": CHECKPOINT, "refs/heads/codex/g027-runtime": CHECKPOINT},
            "preserved local refs")
    tracking = [r["ref"].replace("refs/heads/", "refs/remotes/origin/", 1) for r in remote]
    require(refs["retiredTrackingRefs"] == tracking, "tracking retirement mapping")
    require(refs["remainingTrackingRefs"] == ["refs/remotes/origin/main " + REMOTE_MAIN,
            "refs/remotes/origin/prelaunch-foundation " + CHECKPOINT], "preserved tracking refs")
    command = ["git", "-C", str(ACTIVE), "push", "--atomic", "--porcelain"]
    command += ["--force-with-lease=" + r["ref"] + ":" + r["expectedHead"] for r in remote]
    command += ["origin"] + [":" + r["ref"] for r in remote]
    require(refs["remoteDeletionCommand"] == command, "recorded exact remote deletion scope")
    require(refs["privateRepository"] == refs["repositoryAfter"] == REPOSITORY, "recorded private repository")
    pr_base = "https://github.com/wizards-ecosystem/wizards-ink/pull/"
    require(refs["pr6Before"]["state"] == "OPEN" and refs["pr6Before"]["headRefOid"] == DEPENDENCY,
            "original PR6 state")
    require(refs["pr6After"] == {"headRefOid": DEPENDENCY, "state": "CLOSED", "url": pr_base + "6"}, "PR6 closure")
    pr10 = {"headRefOid": CHECKPOINT, "isDraft": True, "state": "OPEN", "url": pr_base + "10"}
    require(refs["pr10After"] == pr10, "preserved draft PR10")
    require("returned128" in refs["initialReadbackStop"] and "did not repeat" in refs["initialReadbackStop"],
            "missing-ref bookkeeping correction")
    checkpoint = get("execution/checkpoint.json")
    paths = sorted([base + name for base in (RETIREMENT, REFS)
                    for name in (".gitattributes", "README.md", "archive.json", "records.tar.gz", "verify.py")]
                   + ["docs/research/worktree-consolidation-2026-09-05.md"])
    require(checkpoint["head"] == CHECKPOINT and checkpoint["parents"] == [ANCHOR, DEPENDENCY], "checkpoint ancestry")
    require(checkpoint["committedPaths"] == paths and len(paths) == 11, "checkpoint scope")
    require(checkpoint["compilerSourceUnchanged"] is True and checkpoint["dependencyOriginalRetained"] is True
            and checkpoint["pushed"] is False, "checkpoint historical labels")
    require("count of 9" in checkpoint["initialCheckpointAttempt"] and "11 paths" in checkpoint["initialCheckpointAttempt"],
            "artifact count bookkeeping correction")
    push = get("execution/push-readback.json")
    require(push["head"] == CHECKPOINT and push["mainFastForwarded"] is True and push["privatePreparationPushed"] is True,
            "subsequent checkpoint push")
    require(push["repository"] == REPOSITORY and push["pr10"] == pr10 and push["preservedRemoteMain"] == REMOTE_MAIN,
            "push preservation readback")
    require(push["ownerFileSha256"] == OWNER_SHA and push["mainStatusBefore"] == push["mainStatusAfter"], "owner preservation record")
    require(moment(dry["finishedUtc"]) <= moment(removal["startedUtc"]) <= moment(removal["finishedUtc"])
            <= moment(refs["startedUtc"]) <= moment(refs["finishedUtc"]), "cleanup phase chronology")
    inputs = get("references/compiler-inputs.json")
    require(inputs["sha256"] == INPUT_SHA and len(inputs["files"]) == 1608, "compiler map scope")
    aggregate = hashlib.sha256()
    for row in inputs["files"]:
        aggregate.update(json.dumps(row, sort_keys=True).encode())
    require(aggregate.hexdigest() == INPUT_SHA, "compiler map aggregate")
    return {"preflightJoins": 36, "removalJoins": 18, "localRefJoins": 15, "remoteRefJoins": 7,
            "contractMetadataJoins": 11, "checkpoint": CHECKPOINT}, paths, inputs


def git(repository, *args):
    return subprocess.check_output(["git", "--no-replace-objects", "-C", str(repository), *args])


def git_tree(repository, commit):
    result = {}
    for entry in git(repository, "ls-tree", "-r", "-z", commit).split(b"\0"):
        if entry:
            metadata, name = entry.split(b"\t", 1)
            mode, kind, oid = metadata.decode().split()
            if kind == "blob":
                result[name.decode()] = (mode, oid)
    return result


def compiler_path(name):
    path = PurePosixPath(name)
    return name in {"Cargo.lock", "Cargo.toml", "rust-toolchain", "rust-toolchain.toml", "build.rs"} or (
        path.parts[0] == "crates" and "target" not in path.parts) or path.parts[0] == ".cargo"


def verify_repository(repository, payload, manifest, paths, inputs):
    parents = git(repository, "rev-list", "--parents", "-n", "1", CHECKPOINT).decode().split()
    require(parents == [CHECKPOINT, ANCHOR, DEPENDENCY], "immutable checkpoint parents")
    changed = git(repository, "diff-tree", "--no-commit-id", "--name-only", "-r", ANCHOR, CHECKPOINT).decode().splitlines()
    require(changed == paths, "immutable checkpoint changed paths")
    object_cache = {}
    containers = {}
    for member, (source, inner) in REFERENCE_SOURCES.items():
        if source not in object_cache:
            object_cache[source] = git(repository, "show", CHECKPOINT + ":" + source)
        raw = object_cache[source]
        origin = manifest["referenceSources"][member]
        require(identity(raw) == origin["sourceIdentity"], "committed reference source identity")
        oid = git(repository, "rev-parse", CHECKPOINT + ":" + source).decode().strip()
        require(oid == origin["gitBlob"], "committed reference blob")
        if inner:
            if source not in containers:
                containers[source] = unpack(raw)
            raw = containers[source][inner]
        require(raw == payload[member], "committed reference copy")
    retirement = decode(payload["references/retirement-manifest.json"])
    for row in retirement["contractOriginals"]:
        require(identity(containers[RETIREMENT + "records.tar.gz"][row["member"]]) == row["identity"],
                "committed contract original")
    old = {name: value for name, value in git_tree(repository, ANCHOR).items() if compiler_path(name)}
    new = {name: value for name, value in git_tree(repository, CHECKPOINT).items() if compiler_path(name)}
    recorded = keyed(inputs["files"], "file")
    require(old == new and set(old) == set(recorded) and len(old) == 1608, "immutable compiler tree equality")
    process = subprocess.Popen(["git", "--no-replace-objects", "-C", str(repository), "cat-file", "--batch"],
                               stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    try:
        for name, (_, oid) in old.items():
            process.stdin.write((oid + "\n").encode())
            process.stdin.flush()
            header = process.stdout.readline().decode().split()
            require(len(header) == 3 and header[:2] == [oid, "blob"], "compiler blob header")
            data = process.stdout.read(int(header[2]))
            require(process.stdout.read(1) == b"\n", "compiler blob terminator")
            require(hashlib.sha256(data).hexdigest() == recorded[name]["sha256"], "compiler blob SHA256")
    finally:
        process.stdin.close()
        process.stdout.close()
        require(process.wait() == 0, "Git object reader exit")
    ancestors = set(git(repository, "rev-list", CHECKPOINT).decode().splitlines())
    disposition = decode(payload["references/ref-disposition.json"])
    require({row["head"] for row in disposition["worktrees"]} | {DEPENDENCY} <= ancestors, "retired heads retained")
    return {"committedReferenceJoins": 5, "committedContractJoins": 11, "compilerSourceJoins": 1608,
            "checkpointParentsVerified": True, "removedPathsAccessed": False}


def verify_files(files, repository=None):
    require(set(files) == OUTER, "exact outer file inventory")
    manifest = decode(files["archive.json"])
    require(set(manifest["files"]) == OUTER - {"archive.json"}, "manifest outer inventory")
    for name, expected in manifest["files"].items():
        require(identity(files[name]) == expected, "outer identity: " + name)
    require(files[".gitattributes"] == b"* -text\n", "raw-byte attributes")
    payload = unpack(files["records.tar.gz"])
    require(set(payload) == set(manifest["members"]) and len(payload) == 36, "36 exact payload members")
    for name, expected in manifest["members"].items():
        require(identity(payload[name]) == expected, "payload identity: " + name)
    frozen = decode(files["frozen-originals.json"])
    require(len(frozen["files"]) == frozen["fileCount"] == 31 and frozen["rawBytes"] == 1128600, "frozen original scope")
    originals = {name.removeprefix("execution/"): identity(data) for name, data in payload.items() if name.startswith("execution/")}
    require(originals == frozen["files"] and sum(row["bytes"] for row in originals.values()) == 1128600, "frozen raw originals")
    require(set(payload) - {"execution/" + name for name in originals} == set(REFERENCE_SOURCES), "reference scope")
    require(set(manifest["referenceSources"]) == set(REFERENCE_SOURCES), "reference provenance scope")
    for name, (source, inner) in REFERENCE_SOURCES.items():
        origin = manifest["referenceSources"][name]
        require(origin["commit"] == CHECKPOINT and origin["path"] == source and origin["tarMember"] == inner,
                "reference provenance")
    assembly = decode(files["assembly-readback.json"])
    require(assembly["originalsBefore"] == assembly["originalsAfter"] == originals, "assembly continuity")
    require(assembly["referenceSources"] == manifest["referenceSources"], "assembly reference continuity")
    require(moment(frozen["frozenUtc"]) <= moment(assembly["assembledUtc"]), "freeze/assembly chronology")
    result, paths, inputs = verify_records(payload)
    result.update({"passed": True, "payloadFiles": 36, "executionOriginals": 31,
                   "executionRawBytes": 1128600, "archivedHelpersExecuted": False,
                   "repositoryMode": repository is not None})
    if repository is not None:
        result.update(verify_repository(repository, payload, manifest, paths, inputs))
    return result


def main():
    parser = argparse.ArgumentParser(description="Verify retained cleanup records without replaying any helper.")
    parser.add_argument("--repository", type=Path)
    args = parser.parse_args()
    root = Path(__file__).resolve().parent
    entries = list(root.iterdir())
    require(all(path.is_file() and not path.is_symlink() for path in entries), "flat regular archive files")
    files = {path.name: path.read_bytes() for path in entries}
    print(json.dumps(verify_files(files, args.repository), indent=2))


if __name__ == "__main__":
    main()
