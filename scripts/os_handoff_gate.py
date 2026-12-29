"""Check the Wizzy side of the Wizard's OS seam: dependency budgets and the seam crates' dependency closure."""

import json
from pathlib import Path
import subprocess
import sys

HOST_TOOLING = {"cap-std", "libc", "rustix", "windows-sys"}
HOST_BUDGET = {
    "wizc": HOST_TOOLING
    | {
        "wizir",
        "wizexec",
        "wizvm",
        "wizrt",
        "wizhost",
        "serde",
        "serde_json",
        "unicode-width",
        "ct-codecs",
        "ed25519-compact",
    },
    "wizhost": HOST_TOOLING
    | {
        "wizir",
        "wizexec",
        "wizvm",
        "wizgen",
        "wizwasm",
        "wizrt",
        "clap",
        "getrandom",
        "same-file",
        "serde",
        "serde_json",
        "unicode-width",
    },
    "wzi": {"wizc", "wizexec", "wizhost", "wizir", "clap", "serde", "serde_json", "getrandom", "same-file"},
    "wizwasm": {"wizrt", "wasm-encoder", "wasmparser"},
}
# ADR-0230 item 6: each runtime crate's dependencies, and those only an optional feature may add.
RUNTIME_BUDGET = {
    "wizexec": ({"wizir", "cap-std", "corosensei", "libc", "rustix", "windows-sys", "getrandom"}, {"serde", "serde_json"}),
    "wizvm": ({"wizir", "wizexec", "wizcomp"}, {"serde"}),
    "wizgen": ({"wizir", "wizexec", "cranelift", "cranelift-codegen"}, set()),
    "wizcomp": ({"wizir", "wizexec", "wasmtime", "wasmparser"}, set()),
    "wizbin": ({"wizir", "wizexec", "wizrt"}, set()),
    "wizbin-component": ({"wizir", "wizexec", "wizbin", "wizcomp"}, set()),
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


def reached_packages(metadata, start):
    nodes = {node["id"]: node["deps"] for node in metadata["resolve"]["nodes"]}
    names = {package["id"]: package["name"] for package in metadata["packages"]}
    pending = [start]
    seen = set()
    while pending:
        package = pending.pop()
        if package in seen:
            continue
        seen.add(package)
        pending.extend(
            edge["pkg"] for edge in nodes[package] if any(kind["kind"] != "dev" for kind in edge["dep_kinds"])
        )
    return sorted({names[package] for package in seen})


def check_dependencies(root):
    run = subprocess.run(
        ["cargo", "metadata", "--locked", "--format-version", "1"],
        cwd=root,
        capture_output=True,
        text=True,
    )
    if run.returncode:
        return [f"cargo metadata failed: {run.stderr.strip()}"]
    metadata = json.loads(run.stdout)
    packages = {p["name"]: p for p in metadata["packages"] if p["source"] is None}
    failures = []
    for crate, allowed in HOST_BUDGET.items():
        for dependency in packages[crate]["dependencies"]:
            if dependency["kind"] != "dev" and dependency["name"] not in allowed:
                failures.append(f"{crate} depends on {dependency['name']}, outside the host-tooling budget")
    for crate, (allowed, optional) in RUNTIME_BUDGET.items():
        package = packages.get(crate)
        if package is None:
            failures.append(f"missing runtime crate {crate}")
            continue
        for dependency in package["dependencies"]:
            name = dependency["name"]
            if dependency["kind"] == "dev":
                continue
            if name in optional and not dependency["optional"]:
                failures.append(f"{crate} depends on {name} outside an optional feature")
            elif name not in allowed | optional:
                failures.append(f"{crate} depends on {name}, outside its budget")
        if any("custom-build" in t["kind"] for t in package["targets"]):
            failures.append(f"{crate} must not have a build script")
    if "wizgen" in packages:
        nodes = {node["id"]: {edge["name"]: edge["pkg"] for edge in node["deps"]}
                 for node in metadata["resolve"]["nodes"]}
        generator = nodes[packages["wizgen"]["id"]]
        codegen = generator.get("cranelift_codegen")
        if not codegen or codegen != nodes.get(generator.get("cranelift"), {}).get("cranelift_codegen"):
            failures.append("wizgen must use the same code generator as cranelift")
    if "wizbin" in packages:
        for name in reached_packages(metadata, packages["wizbin"]["id"]):
            if name in {"wizbin-component", "wizcomp"} or name.startswith("wasmtime"):
                failures.append(f"wizbin transitively depends on component runtime crate {name}")
    # ADR-0225 item 8: the hosts an installed toolchain ships do not link the frozen bootstrap crate.
    for crate in ("wizhost", "wizrun"):
        if "wizc" in reached_packages(metadata, packages[crate]["id"]):
            failures.append(f"{crate} transitively depends on wizc")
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
