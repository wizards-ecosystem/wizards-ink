"""Rehearse the compiler package's synthetic language-level transition.

Use a toolchain reading the rehearsal level and a reviewed Git patch whose
paths are relative to compiler/. The patch resolves the targeted diagnostics at
2026. The ordinary migration command then moves the package to rehearsal.
"""

import argparse
import json
import shutil
import subprocess
import tomllib
from pathlib import Path

from bootstrap_artifacts import fingerprint, tree_fingerprint
from toolchain import EXE, IMAGE_HOST


ROOT = Path(__file__).resolve().parent.parent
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


def rehearse(wzi, resolutions, out):
    require(not out.is_relative_to(ROOT), "choose an evidence directory outside the checkout")
    out.mkdir()
    source = out / "compiler"
    shutil.copytree(ROOT / "compiler", source)
    patch = out / "resolutions.diff"
    shutil.copyfile(resolutions, patch)
    (out / "probe.wzi").write_bytes(PROBE)

    def run(label, *command, status=0, input=b""):
        print(f"{label}: {' '.join(map(str, command))}", flush=True)
        result = subprocess.run(command, cwd=source, input=input, capture_output=True)
        (out / f"{label}.stdout").write_bytes(result.stdout)
        (out / f"{label}.stderr").write_bytes(result.stderr)
        (out / f"{label}.exit").write_text(f"{result.returncode}\n", encoding="utf-8")
        require(result.returncode == status, f"{label} exited {result.returncode}, expected {status}")
        return result

    compiler = toolchain_inputs(wzi)
    version = run("toolchain", wzi, "--version").stdout.decode().strip()
    levels = json.loads(run("levels", wzi, "levels", "--json").stdout)
    require(
        levels["current"] == "2026" and "rehearsal" in levels["supported"],
        "use a 2026 toolchain that reads the rehearsal level",
    )

    def level():
        with (source / "wzi.toml").open("rb") as manifest:
            return tomllib.load(manifest)["package"]["level"]

    def check(label):
        run(label, wzi, "check", "--offline", "--deny-warnings")

    def probe(label):
        result = run(label, wzi, "run", "--offline", "--seed", "0", "--", "internal", "syntax", input=PROBE)
        lines = result.stdout.splitlines()
        require(
            not result.stderr and lines and lines[0].startswith(b"token ") and lines[-1].startswith(b'format "'),
            f"{label} did not produce a complete syntax and formatting dump",
        )
        return result.stdout

    require(level() == "2026", "the compiler package must start at level 2026")
    before = tree_fingerprint(source)
    check("check-before")
    refusal = run("migration-refused", wzi, "fix", "--offline", "--to", "rehearsal", "--json", status=1)
    refused = json.loads(refusal.stdout)["error"]
    require(
        refused["code"] == "migration-left-errors" and "byte-count-at-level" in refused["message"],
        "the original package must exercise the targeted byte_count refusal",
    )
    rolled_back = tree_fingerprint(source)
    require(before == rolled_back, "a refused migration changed the package")
    reference = probe("probe-before")

    run("resolve", "git", "apply", patch)
    require(level() == "2026", "resolve targeted diagnostics before changing the language level")
    resolved = tree_fingerprint(source)
    check("check-resolved")
    preview = run(
        "migration-preview", wzi, "fix", "--offline", "--to", "rehearsal", "--check", "--json", status=1
    )
    planned = json.loads(preview.stdout)
    if "error" in planned:
        raise ValueError(f'migration preview refused: {planned["error"]["message"]}')
    require(planned["fixed"] and not planned["withheld"], "expected a full package migration")
    require(resolved == tree_fingerprint(source), "a migration preview changed the package")

    moved = run("migration-applied", wzi, "fix", "--offline", "--to", "rehearsal", "--json")
    applied = json.loads(moved.stdout)
    require(applied == {**planned, "applied": True}, "the migration differed from its preview")
    require(level() == "rehearsal", "the migration did not write the manifest's target level")
    after = tree_fingerprint(source)
    require(after != resolved, "the migration did not change the source tree")
    check("check-after")
    require(probe("probe-after") == reference, "the migrated compiler's output changed")
    require(compiler == toolchain_inputs(wzi), "the toolchain changed during the rehearsal")

    report = {
        "kind": "wizzy-migration-rehearsal-v1",
        "toolchain": {"version": version, "levels": levels, **compiler},
        "resolutions": fingerprint(patch),
        "trees": {"before": before, "refused": rolled_back, "resolved": resolved, "after": after},
        "migrated_modules": applied["fixed"],
        "probe_source": fingerprint(out / "probe.wzi"),
        "probe": fingerprint(out / "probe-before.stdout"),
    }
    (out / "manifest.json").write_text(
        json.dumps(report, indent=2, sort_keys=True) + "\n", encoding="utf-8"
    )
    print(f"migration rehearsal passed ({len(applied['fixed'])} modules): {out}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--wzi", type=Path, required=True, help="wzi that reads the rehearsal level")
    parser.add_argument(
        "--resolutions", type=Path, required=True, help="reviewed Git patch with paths relative to compiler/"
    )
    parser.add_argument("--out", type=Path, required=True, help="fresh evidence directory")
    args = parser.parse_args()
    try:
        rehearse(args.wzi.resolve(strict=True), args.resolutions.resolve(strict=True), args.out.resolve())
    except (OSError, ValueError) as error:
        parser.exit(1, f"migration rehearsal: {error}\n")


if __name__ == "__main__":
    main()
