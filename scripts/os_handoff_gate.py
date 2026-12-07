"""Check the Wizzy side of the Wizard's OS seam: dependency budgets and the seam crates' dependency closure."""

import json
from pathlib import Path
import subprocess
import sys

HOST_TOOLING = {"cap-std", "libc", "rustix", "windows-sys", "wasmtime"}
HOST_BUDGET = {
    "wizc": HOST_TOOLING
    | {
        "wizir",
        "wizrt",
        "serde",
        "serde_json",
        "unicode-width",
        "cranelift",
        "ct-codecs",
        "ed25519-compact",
        "wasmparser",
        "getrandom",
    },
    "wzi": HOST_TOOLING | {"wizc", "wizrt", "clap", "serde", "serde_json", "getrandom", "same-file"},
}
SEAM_DEPENDENCIES = {
    "wizir": set(),
    "wizrt": set(),
    "wizrun": {("wizrt", None)},
    "wizrt-target-witness": {("wizrt", None), ("wizc", "dev")},
}
LIBRARY_ROOTS = {
    "wizir": "crates/wizir/src/lib.rs",
    "wizrt": "crates/wizrt/src/lib.rs",
    "wizrt-target-witness": "crates/wizrt-target-witness/src/lib.rs",
}


def check_dependencies(root):
    run = subprocess.run(
        ["cargo", "metadata", "--locked", "--format-version", "1"],
        cwd=root,
        capture_output=True,
        text=True,
    )
    if run.returncode:
        return [f"cargo metadata failed: {run.stderr.strip()}"]
    packages = {p["name"]: p for p in json.loads(run.stdout)["packages"] if p["source"] is None}
    failures = []
    for crate, allowed in HOST_BUDGET.items():
        for dependency in packages[crate]["dependencies"]:
            if dependency["kind"] != "dev" and dependency["name"] not in allowed:
                failures.append(f"{crate} depends on {dependency['name']}, outside the host-tooling budget")
    for crate, expected in SEAM_DEPENDENCIES.items():
        package = packages[crate]
        actual = {(d["name"], d["kind"]) for d in package["dependencies"]}
        if actual != expected or any(d["source"] for d in package["dependencies"]):
            failures.append(f"{crate} must depend on exactly {sorted(expected, key=str)}, not {sorted(actual, key=str)}")
        if any("custom-build" in t["kind"] for t in package["targets"]):
            failures.append(f"{crate} must not have a build script")
        if crate in LIBRARY_ROOTS and not any(
            t["kind"] == ["lib"] and Path(t["src_path"]).resolve() == (root / LIBRARY_ROOTS[crate]).resolve()
            for t in package["targets"]
        ):
            failures.append(f"{crate} library target is not {LIBRARY_ROOTS[crate]}")
    return failures


def main():
    root = Path.cwd()
    failures = check_dependencies(root)
    for failure in failures:
        print(failure, file=sys.stderr)
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
