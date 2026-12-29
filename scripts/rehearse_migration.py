"""Rehearse the synthetic language-level transition over every package of the repository.

Use a toolchain reading the rehearsal level and a reviewed patch with repository-relative
paths that resolves the targeted diagnostics at 2026. The tracked tree is copied once, and
each directory holding a tracked wzi.toml is rehearsed in turn from that copy: a package
that checks at the current level is migrated with the ordinary command, then restored so
that the next package resolves its dependencies against the unmigrated tree.
"""

import argparse
import json
import os
import re
import shutil
import subprocess
import tomllib
from pathlib import Path, PurePosixPath

from bootstrap_artifacts import fingerprint, tree_fingerprint
from toolchain import EXE, IMAGE_HOST


ROOT = Path(__file__).resolve().parent.parent
TARGET = "rehearsal"
PROGRAM = PurePosixPath("compiler")
WITHOUT_PACKAGE = (
    "sources with no package file have no language level to migrate: they follow the toolchain's current level"
)
PROBE = '''fn main() uses io {
var place = "Étoile 🐈"
place = "桜 {place}"
print(place)
}
'''.encode()


def require(condition, message):
    if not condition:
        raise ValueError(message)


def toolchain_inputs(wzi):
    inputs = fingerprint(wzi)
    root = wzi.parent.parent
    library = root / "lib" / "wizzy"
    metadata = library / "toolchain.toml"
    if metadata.is_file():
        inputs["installation"] = {
            "toolchain.toml": fingerprint(metadata),
            "std": tree_fingerprint(library / "std"),
            "wizhost": fingerprint(root / IMAGE_HOST),
            "wizfiles": fingerprint(root / "bin" / f"wizfiles{EXE}"),
        }
    return inputs


def tracked():
    listed = subprocess.run(["git", "ls-files", "-z"], cwd=ROOT, capture_output=True, check=True).stdout
    return [PurePosixPath(path) for path in listed.decode().split("\0") if path]


def owner(path, packages):
    owners = [package for package in packages if path.is_relative_to(package)]
    require(owners, f"{path} belongs to no package")
    return max(owners, key=lambda package: len(package.parts))


def resolutions_by_package(text, packages):
    lines = text.splitlines(keepends=True)
    patches = {}
    index = 0
    while index < len(lines):
        start = index
        header = None
        if lines[index].startswith("diff --git "):
            match = re.fullmatch(r"diff --git a/(.+) b/\1", lines[index].rstrip("\n"))
            require(match, f"resolutions line {index + 1}: expected one unchanged file path")
            header = match.group(1)
            index += 1
            if index < len(lines) and lines[index].startswith("index "):
                index += 1
        require(index + 1 < len(lines), f"resolutions line {index + 1}: missing file headers")
        old, new = lines[index:index + 2]
        require(
            old.startswith("--- a/") and new.startswith("+++ b/") and old[6:] == new[6:],
            f"resolutions line {index + 1}: expected a `--- a/` and `+++ b/` header for one file",
        )
        written = old[6:].rstrip("\n")
        path = PurePosixPath(written)
        require(not path.is_absolute() and written == path.as_posix() and ".." not in path.parts, f"invalid resolution path: {written}")
        require(header is None or header == path.as_posix(), f"{path}: diff header names another file")
        require(path.suffix == ".wzi", f"a reviewed resolution edits only Wizzy source, not {path}")
        index += 2
        hunks = 0
        while index < len(lines) and lines[index].startswith("@@ "):
            hunks += 1
            counts = re.match(r"@@ -\d+(?:,(\d+))? \+\d+(?:,(\d+))? @@", lines[index])
            require(counts, f"resolutions line {index + 1}: malformed hunk header")
            old_left, new_left = (int(count) if count is not None else 1 for count in counts.groups())
            index += 1
            while old_left or new_left:
                require(index < len(lines), f"{path}: hunk ends early")
                kind = lines[index][:1]
                if kind == "\\":
                    index += 1
                    continue
                require(kind in (" ", "-", "+"), f"{path}: invalid hunk line {index + 1}")
                old_left -= kind != "+"
                new_left -= kind != "-"
                require(old_left >= 0 and new_left >= 0, f"{path}: hunk exceeds its header")
                index += 1
            while index < len(lines) and lines[index].startswith("\\"):
                index += 1
        require(hunks, f"{path}: no hunk")
        package = owner(path, packages)
        patches[package] = patches.get(package, "") + "".join(lines[start:index])
    return patches


def first_code(stdout):
    found = json.loads(stdout)
    if isinstance(found, dict):
        return found["error"]["code"]
    return found[0]["code"]


def rehearse(wzi, resolutions, out):
    require(not out.is_relative_to(ROOT), "choose an evidence directory outside the checkout")
    out.mkdir()
    files = tracked()
    packages = sorted(path.parent for path in files if path.name == "wzi.toml")
    require(PROGRAM in packages, f"{PROGRAM} must hold a package file")
    patch = out / "resolutions.diff"
    shutil.copyfile(resolutions, patch)
    pending = resolutions_by_package(patch.read_text(encoding="utf-8"), packages)
    (out / "probe.wzi").write_bytes(PROBE)

    pristine = out / "source"
    for path in files:
        (pristine / path).parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(ROOT / path, pristine / path, follow_symlinks=False)
    work = out / "work"
    shutil.copytree(pristine, work, symlinks=True)

    environment = {**os.environ, "GIT_CEILING_DIRECTORIES": str(out)}

    def run(logs, cwd, label, *command, status=0, input=b""):
        result = subprocess.run(command, cwd=cwd, input=input, capture_output=True, env=environment)
        (logs / f"{label}.stdout").write_bytes(result.stdout)
        (logs / f"{label}.stderr").write_bytes(result.stderr)
        (logs / f"{label}.exit").write_text(f"{result.returncode}\n", encoding="utf-8")
        require(
            status is None or result.returncode == status,
            f"{logs.name}: {label} exited {result.returncode}, expected {status}",
        )
        return result

    compiler = toolchain_inputs(wzi)
    version = run(out, out, "toolchain", wzi, "--version").stdout.decode().strip()
    levels = json.loads(run(out, out, "levels", wzi, "levels", "--json").stdout)
    require(
        levels["current"] == "2026" and TARGET in levels["supported"],
        "use a 2026 toolchain that reads the rehearsal level",
    )

    def rehearse_package(package, logs):
        place = work / package
        name = package.as_posix()

        def check(label, *flags, status=0):
            return run(logs, place, label, wzi, "check", *flags, "--deny-warnings", "--format", "json",
                       status=status)

        def migrate(label, *flags, status):
            return json.loads(run(logs, place, label, wzi, "fix", "--offline", "--to", TARGET, "--json", *flags,
                                  status=status).stdout)

        def probe(label):
            result = run(logs, place, label, wzi, "run", "--offline", "--seed", "0", "--", "internal", "syntax",
                         input=PROBE)
            lines = result.stdout.splitlines()
            require(
                not result.stderr and lines and lines[0].startswith(b"token ") and lines[-1].startswith(b'format "'),
                f"{label} did not produce a complete syntax and formatting dump",
            )
            return result.stdout

        # Every registry is a directory, so the one check that may fill `.wzi/cache` from the copy reaches no network.
        checked = check("check-before", status=None)
        if checked.returncode != 0:
            return {"outcome": "does not check at the current level", "code": first_code(checked.stdout)}
        before = tree_fingerprint(place)
        first = migrate("migration-planned", "--check", status=1)
        require(before == tree_fingerprint(place), f"{name}: a migration preview changed the package")
        report = {"trees": {"before": before}}
        if "error" in first:
            refused = first["error"]
            if refused["code"] == "no-such-migration":
                return {"outcome": "not at the current level", "code": refused["code"]}
            sites = set(re.findall(r": error\[([a-z0-9-]+)\]: ", refused["message"]))
            require(
                refused["code"] == "migration-left-errors" and sites == {"byte-count-at-level"},
                f"{name}: the migration refused for something other than the targeted byte_count: {refused['message']}",
            )
            require(
                migrate("migration-refused", status=1) == first,
                f"{name}: the refused migration differed from its preview",
            )
            report["trees"]["refused"] = tree_fingerprint(place)
            require(before == report["trees"]["refused"], f"{name}: a refused migration changed the package")
            require(package in pending, f"{name}: targeted sites have no reviewed resolution")
            reference = probe("probe-before") if package == PROGRAM else None
            resolution = logs / "resolutions.diff"
            resolution.write_text(pending.pop(package), encoding="utf-8")
            run(logs, work, "resolve", "git", "apply", resolution)
            report["resolutions"] = fingerprint(resolution)
            resolved = tree_fingerprint(place)
            require(resolved != before, f"{name}: the reviewed resolutions changed nothing")
            report["trees"]["resolved"] = resolved
            check("check-resolved", "--offline")
            planned = migrate("migration-preview", "--check", status=1)
            if "error" in planned:
                raise ValueError(f'{name}: migration preview refused: {planned["error"]["message"]}')
            require(resolved == tree_fingerprint(place), f"{name}: a migration preview changed the package")
            report["outcome"] = "migrated after reviewed resolutions"
        else:
            require(package not in pending, f"{name}: a reviewed resolution for a package with nothing to resolve")
            require(package != PROGRAM, f"{PROGRAM} must exercise the targeted byte_count refusal")
            resolved, planned, reference = before, first, None
            report["outcome"] = "migrated with nothing to resolve"
        require(not planned["withheld"], f"{name}: the migration withheld fixes")
        applied = migrate("migration-applied", status=0)
        require(applied == {**planned, "applied": True}, f"{name}: the migration differed from its preview")
        with (place / "wzi.toml").open("rb") as manifest:
            require(tomllib.load(manifest)["package"].get("level") == TARGET,
                    f"{name}: the migration did not write the manifest's target level")
        after = tree_fingerprint(place)
        require(after != resolved, f"{name}: the migration did not change the package")
        report["trees"]["after"] = after
        check("check-after", "--offline")
        if reference is not None:
            require(probe("probe-after") == reference, f"{name}: the migrated compiler's output changed")
            report["probe"] = fingerprint(logs / "probe-before.stdout")
        report["migrated_modules"] = applied["fixed"]
        return report

    outcomes = {}
    for package in packages:
        logs = out / "packages" / package
        logs.mkdir(parents=True, exist_ok=True)
        outcome = rehearse_package(package, logs)
        print(f"{package}: {outcome['outcome']}" + (f" ({outcome['code']})" if "code" in outcome else ""), flush=True)
        if outcome["outcome"].startswith("migrated"):
            shutil.move(work / package, logs / "migrated")
        else:
            shutil.rmtree(work / package)
        shutil.copytree(pristine / package, work / package, symlinks=True)
        outcomes[package.as_posix()] = outcome
    require(not pending, f"reviewed resolutions applied to no refused package: {sorted(map(str, pending))}")
    require(
        outcomes[PROGRAM.as_posix()]["outcome"] == "migrated after reviewed resolutions",
        f"{PROGRAM} did not complete the rehearsal",
    )
    require(compiler == toolchain_inputs(wzi), "the toolchain changed during the rehearsal")

    classes = {}
    for outcome in outcomes.values():
        classes[outcome["outcome"]] = classes.get(outcome["outcome"], 0) + 1
    report = {
        "kind": "wizzy-migration-rehearsal-v2",
        "toolchain": {"version": version, "levels": levels, **compiler},
        "resolutions": fingerprint(patch),
        "source": tree_fingerprint(pristine),
        "probe_source": fingerprint(out / "probe.wzi"),
        "without_package": WITHOUT_PACKAGE,
        "classes": classes,
        "packages": outcomes,
    }
    (out / "manifest.json").write_text(json.dumps(report, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    for outcome, count in sorted(classes.items()):
        print(f"{count} {outcome}")
    print(WITHOUT_PACKAGE)
    migrated = sum(count for outcome, count in classes.items() if outcome.startswith("migrated"))
    print(f"migration rehearsal passed ({migrated} of {len(packages)} packages migrated): {out}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--wzi", type=Path, required=True, help="wzi that reads the rehearsal level")
    parser.add_argument(
        "--resolutions", type=Path, required=True, help="reviewed patch with repository-relative paths"
    )
    parser.add_argument("--out", type=Path, required=True, help="fresh evidence directory")
    args = parser.parse_args()
    try:
        rehearse(args.wzi.resolve(strict=True), args.resolutions.resolve(strict=True), args.out.resolve())
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"migration rehearsal: {error}\n")


if __name__ == "__main__":
    main()
