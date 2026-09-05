import argparse
import hashlib
import io
import json
from pathlib import Path, PurePosixPath
import subprocess
import tarfile


ROOT = Path(__file__).resolve().parent


def identity(raw):
    return {"bytes": len(raw), "sha256": hashlib.sha256(raw).hexdigest()}


def relative(name):
    path = PurePosixPath(name)
    assert name and path.as_posix() == name and not path.is_absolute(), name
    assert all(part not in {".", ".."} for part in path.parts), name
    assert "\\" not in name and ":" not in name, name
    return path


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--git-root", type=Path)
    args = parser.parse_args()
    inventory = json.loads((ROOT / "inventory.json").read_bytes())
    expected = {"inventory.json", "records.tar.gz", *inventory["support"]}
    actual = set()
    for path in ROOT.rglob("*"):
        assert not path.is_symlink(), path
        if path.is_file():
            actual.add(path.relative_to(ROOT).as_posix())
    assert actual == expected
    for name, row in inventory["support"].items():
        assert identity((ROOT / relative(name)).read_bytes()) == row
    packed = (ROOT / "records.tar.gz").read_bytes()
    assert identity(packed) == inventory["storage"]
    files = {}
    with tarfile.open(fileobj=io.BytesIO(packed), mode="r:gz") as archive:
        for member in archive:
            relative(member.name)
            assert member.isfile() and member.name not in files
            assert member.size == inventory["files"][member.name]["bytes"]
            raw = archive.extractfile(member).read()
            assert identity(raw) == inventory["files"][member.name]
            files[member.name] = raw
    assert set(files) == set(inventory["files"])
    plan = json.loads(files["plan/readback.json"])
    omitted = plan["inventoryRootPatchDuplicate"]
    for packet in inventory["packets"]:
        prefix, name = packet["prefix"], packet["inventory"]
        raw = files[prefix + "/" + name]
        assert identity(raw) == packet["identity"]
        source = json.loads(raw)
        expected_names = {name, *source["files"]}
        present = {key.removeprefix(prefix + "/") for key in files if key.startswith(prefix + "/")}
        skipped = {"wizards-ink-tracked.patch"} if prefix == "inventory" else set()
        assert present == expected_names - skipped
        for path, row in source["files"].items():
            recorded = {key: row[key] for key in ("bytes", "sha256")}
            if path in skipped:
                assert recorded == {key: omitted[key] for key in recorded}
            else:
                assert identity(files[prefix + "/" + path]) == recorded
    if args.git_root:
        repo = args.git_root.resolve()

        def git(*argv):
            return subprocess.check_output(["git", *argv], cwd=repo)

        def blob(commit, name):
            relative(name)
            result = subprocess.run(
                ["git", "show", commit + ":" + name], cwd=repo, capture_output=True
            )
            return result.stdout if result.returncode == 0 else None

        raw = git("diff", "--binary", omitted["base"], omitted["end"], "--", *omitted["selectedPaths"])
        assert identity(raw) == {key: omitted[key] for key in ("bytes", "sha256")}
        for history in plan["histories"].values():
            commit = history["commit"]
            assert git("rev-parse", commit + "^{tree}").decode().strip() == history["tree"]
            assert git("rev-parse", commit + "^").decode().strip() == history["parent"]
            assert identity(git("diff", "--binary", history["parent"], commit)) == history["patch"]
            for row in history["paths"]:
                for stage, revision in (("base", history["parent"]), ("isolated", commit), ("main", plan["main"])):
                    raw = blob(revision, row["path"])
                    assert (None if raw is None else identity(raw)) == row[stage]
        for row in plan["combinedSourceJoins"]:
            for commit in (plan["inferenceIntegration"], plan["main"]):
                raw = blob(commit, row["path"])
                if row["kind"] == "deleted":
                    assert raw is None
                else:
                    assert raw is not None and identity(raw)["sha256"] == row["sha256"]
        for row in plan["committedArchiveReferences"] + plan["committedSupportSources"]:
            raw = blob(plan["main"], row["path"])
            assert raw is not None
            assert identity(raw) == {key: row[key] for key in ("bytes", "sha256")}
        for commit in plan["reachableBases"]:
            subprocess.run(["git", "merge-base", "--is-ancestor", commit, plan["main"]], cwd=repo, check=True)
    print(json.dumps({"verifiedFiles": len(files), "gitHistoryVerified": bool(args.git_root)}))


if __name__ == "__main__":
    main()
