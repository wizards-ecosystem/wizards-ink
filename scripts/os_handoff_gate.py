"""Check the Wizzy side of the Wizard's OS seam: dependency budgets, runtime shape, driver exports."""

import json
from pathlib import Path
import re
import subprocess
import sys

HOST_TOOLING = {"cap-std", "libc", "rustix", "windows-sys", "wasmtime"}
HOST_BUDGET = {
    "wizc": HOST_TOOLING
    | {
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
    "wzi": HOST_TOOLING | {"wizc", "clap", "serde", "serde_json", "getrandom", "same-file"},
}
SEAM_DEPENDENCIES = {
    "wizrt": set(),
    "wizrun": {("wizrt", None)},
    "wizrt-target-witness": {("wizrt", None), ("wizc", "dev")},
}
LIBRARY_ROOTS = {
    "wizrt": "crates/wizrt/src/lib.rs",
    "wizrt-target-witness": "crates/wizrt-target-witness/src/lib.rs",
}
ABI_TOKENS = {
    "ARTIFACT_ABI": "wizzy.bytecode-v1",
    "RUNTIME_ABI": "wizzy.runtime-v1",
    "EFFECTS_ABI": "wizzy.effects-v1",
}
TARGET_DRIVER_EXPORTS = {
    "Completion",
    "FailureKind",
    "Fault",
    "Handle",
    "Request",
    "RingOp",
    "TargetDriver",
    "Ticket",
}


def attribute(source, text):
    return re.search(rf"^{re.escape(text)}\s*$", source, re.MULTILINE) is not None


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


def check_crate_roots(root):
    failures = []
    for crate, relative in LIBRARY_ROOTS.items():
        source = (root / relative).read_text(encoding="utf-8")
        required = ["#![no_std]", "extern crate alloc;"]
        if crate == "wizrt":
            required.append("#![forbid(unsafe_code)]")
        for text in required:
            if not attribute(source, text):
                failures.append(f"{relative} does not declare {text}")
        for path in (root / relative).parent.rglob("*.rs"):
            if re.search(r"\bextern\s+crate\s+std\b", path.read_text(encoding="utf-8")):
                failures.append(f"{path.relative_to(root).as_posix()} links std")
    return failures


def check_runtime_library(root):
    source = (root / LIBRARY_ROOTS["wizrt"]).read_text(encoding="utf-8")
    failures = []
    for name, value in ABI_TOKENS.items():
        if re.search(rf'^pub const {name}: &str = "{re.escape(value)}";\s*$', source, re.MULTILINE) is None:
            failures.append(f"wizrt does not declare {name} as {value}")
    exported = re.search(r"^pub use driver::\{([^}]*)\};", source, re.MULTILINE)
    names = {n.strip() for n in exported.group(1).split(",")} - {""} if exported else set()
    if names != TARGET_DRIVER_EXPORTS or not attribute(source, "mod driver;"):
        failures.append("wizrt lib.rs does not re-export exactly the TargetDriver contract from a private driver module")
    return failures


def main():
    root = Path.cwd()
    failures = check_crate_roots(root) + check_runtime_library(root) + check_dependencies(root)
    for failure in failures:
        print(failure, file=sys.stderr)
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
