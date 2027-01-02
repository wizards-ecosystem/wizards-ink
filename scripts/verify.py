"""Run the checks a moment needs, by trigger (CONTRIBUTING.md, "When each check runs").

`changed` maps the paths a change touched to the deep checks that cover them and runs only those.
`bootstrap` builds the compiler through three generations in a fresh directory.
`generations` compares retained compilers with each other and with the VM.
`seed` rebuilds a retained bootstrap from archives of its source, crates and Rust installers.
`gates` runs the `wzi` suites, the native, component and package gates and a short image mutation run against
a staged Wizzy compiler.
`land` is the landing check a batch passes before `main` moves: every Cargo step uses the `fuzz`
profile, so it builds the workspace once. `night` runs unattended on Linux at a clean HEAD: it writes
`<out>/<revision>/manifest.json`, with the digest of every retained file, and `findings.md`, compared
with the previous night. `fixed-point` reads the parts of a night at one revision and says which of the eleven
checks of ADR-0225 item 1 hold. `ci --job NAME` runs the CI jobs by name and `deep --job NAME` the deep checks;
the workflows install toolchains and check nothing of their own. `plan` prints the checks verify.yml runs,
one hosted runner each. `--dry` prints a plan and runs nothing.
"""

from __future__ import annotations

import argparse
import fnmatch
import functools
import importlib.util
import json
import os
import platform
import re
import shutil
import signal
import subprocess
import sys
import tarfile
import tempfile
import time
from collections.abc import Callable
from datetime import datetime, timezone
from pathlib import Path
from tempfile import TemporaryDirectory

import bootstrap_artifacts
import seed
import seed_inputs

ROOT = Path(__file__).resolve().parent.parent
# Defaults for the site build; a caller that sets one, such as a promoted build, wins.
SITE_ENV = {"BASE_PATH": "/", "SITE_PUBLIC": "0", "SITE_URL": "https://wizzylang.org"}
OUT = ROOT / "target" / "check"
IDENTITIES = OUT / "identities"
EXE = ".exe" if os.name == "nt" else ""
EXAMPLES = ("examples/v0.1", "examples/v0.2", "examples/v0.3")
PORTABLE = (
    "crates/wizc/tests/fixtures/embedded/programs/artifact/"
    "compiler_vm_and_detached_runtime_agree_on_the_scalar_contract-01.wzi"
)
PUBLISHED = ("wizrt", "wizir", "wizexec", "wizcomp", "wizgen", "wizvm", "wizwasm", "wizhost", "wizc", "wizrun", "wzi")
LICENCE_FILES = ("LICENSE-MIT", "LICENSE-APACHE", "NOTICE", "TRADEMARK.md")
WRANGLER = "wrangler@4.129.0"

Command = tuple[str, ...]
Step = Command | Callable[[Path], str | None]

RELEASE_WZI = ("cargo", "build", "--release", "--locked", "-p", "wzi")
TEST = ("cargo", "test", "--locked", "--no-fail-fast", "--profile", "fuzz")
AGENT_REFERENCE = ("node", "scripts/generate_agent_reference.mjs", "--check")


def run(argv: list[str], cwd: Path, env: dict[str, str] | None = None, **kwargs) -> subprocess.CompletedProcess:
    resolved = shutil.which(argv[0], path=(env or os.environ).get("PATH")) or argv[0]
    return subprocess.run([resolved, *argv[1:]], cwd=cwd, env=env, **kwargs)


@functools.cache
def cargo_metadata() -> dict:
    answer = run(
        ["cargo", "metadata", "--no-deps", "--locked", "--format-version", "1"],
        ROOT, capture_output=True, text=True,
    )
    if answer.returncode:
        raise VerifyError(f"cargo metadata failed: {answer.stderr.strip()}")
    return json.loads(answer.stdout)


def target_directory() -> Path:
    return Path(cargo_metadata()["target_directory"])


def release_wzi() -> Path:
    return target_directory() / "release" / f"wzi{EXE}"


def examples_check(root: Path) -> str | None:
    files = []
    for directory in EXAMPLES:
        found = sorted((root / directory).glob("*.wzi"))
        if not found:
            return f"{directory} holds no example"
        files.extend(found)
    for file in files:
        if run([str(release_wzi()), "check", "--deny-warnings", str(file)], root).returncode:
            return f"{file.relative_to(root).as_posix()} does not check clean"
    if run([str(release_wzi()), "fmt", "--check", *EXAMPLES], root).returncode:
        return "an example is not in canonical form"
    return None


def reproducible_artifact(root: Path) -> str | None:
    built = []
    for _ in range(2):
        with tempfile.TemporaryDirectory() as directory:
            source = Path(directory) / "main.wzi"
            output = Path(directory) / "program.wzb"
            shutil.copy(root / PORTABLE, source)
            if run([str(release_wzi()), "build", str(source), "--emit", "image", "--output", str(output)], root).returncode:
                return "the portable artifact does not build"
            built.append(output.read_bytes())
    return None if built[0] == built[1] else "the portable artifact differs between clean directories"


def said(what: str, answer: subprocess.CompletedProcess) -> str:
    return f"{what} (exit {answer.returncode}):\n{answer.stdout}{answer.stderr}"


def standalone(root: Path) -> str | None:
    """A pinned package runs with only the `wzi` binary, from the registry and then from its cache alone."""
    with tempfile.TemporaryDirectory() as tools, tempfile.TemporaryDirectory() as scratch:
        shutil.copy(release_wzi(), Path(tools) / release_wzi().name)
        work = Path(scratch)
        shutil.copytree(root / "crates/wizc/tests/fixtures/packages", work, dirs_exist_ok=True)
        app = work / "app"
        clean = {"PATH": tools, "HOME": scratch, "SystemRoot": os.environ.get("SystemRoot", "")}

        def wzi(*args: str) -> subprocess.CompletedProcess:
            return run(["wzi", *args], app, clean, capture_output=True, text=True)

        identities = []
        for step, flags in (("from its registry", ()), ("from its cache alone", ("--offline",))):
            ran = wzi("run", *flags)
            if ran.returncode or ran.stdout != "total 22\n":
                return said(f"the package does not run {step}", ran)
            answer = wzi("capabilities", "--json", *flags)
            if answer.returncode:
                return said(f"capabilities fail {step}", answer)
            identities.append(json.loads(answer.stdout)["dependencies"]["identity"])
            if not flags:
                (work / "registry").rename(work / "registry.away")
        shutil.rmtree(app / ".wzi")
        empty = wzi("run", "--offline")
        if empty.returncode == 0:
            return said("an empty cache built offline", empty)
        (work / "registry.away").rename(work / "registry")
        back = wzi("run")
        if back.returncode:
            return said("the package does not run once its registry is back", back)
        answer = wzi("capabilities", "--json")
        if answer.returncode:
            return said("capabilities fail once the registry is back", answer)
        identities.append(json.loads(answer.stdout)["dependencies"]["identity"])
    if len(set(identities)) != 1:
        return f"the program identity moved: {identities}"
    IDENTITIES.mkdir(parents=True, exist_ok=True)
    (IDENTITIES / f"{platform.system().lower()}.txt").write_text(identities[0] + "\n", encoding="utf-8")
    return None


def identity(root: Path) -> str | None:
    paths = sorted(IDENTITIES.rglob("*.txt"))
    hosts = sorted(path.stem for path in paths)
    if hosts != ["darwin", "linux", "windows"]:
        return f"expected one macOS, Linux and Windows program identity each, found {hosts}"
    seen = {path.read_text(encoding="utf-8").strip() for path in paths}
    if not all(re.fullmatch(r"[0-9a-f]{64}", digest) for digest in seen):
        return "a program identity is not a SHA-256 digest"
    return None if len(seen) == 1 else f"the hosts printed different identities: {sorted(seen)}"


def licence_texts(root: Path) -> str | None:
    """Each published crate's archive carries the licence texts; an absent NOTICE is a weaker licence under Apache-2.0 4(d)."""
    versions = {package["name"]: package["version"] for package in cargo_metadata()["packages"]}
    for crate in PUBLISHED:
        name = f"{crate}-{versions[crate]}"
        with tarfile.open(target_directory() / "package" / f"{name}.crate") as archive:
            for text in LICENCE_FILES:
                member = archive.extractfile(f"{name}/{text}")
                if member is None or member.read() != (root / text).read_bytes():
                    return f"{name}.crate does not carry {text} as the repository has it"
    return None


def wrangler_dry_run(root: Path) -> str | None:
    if run(["npx", "--yes", WRANGLER, "deploy", "--dry-run"], root / "site", {**SITE_ENV, **os.environ}).returncode:
        return "the Worker static asset bundle does not validate"
    return None


JOBS: dict[str, tuple[Step, ...]] = {
    "format": (
        ("cargo", "fmt", "--all", "--check"),
    ),
    "lint": (
        ("cargo", "run", "--locked", "--profile", "fuzz", "-p", "wizir-instructions", "--", "--check"),
        ("cargo", "clippy", "--locked", "--profile", "fuzz", "--workspace", "--all-targets", "--", "-D", "warnings"),
    ),
    "test": (
        (*TEST, "--workspace"),
    ),
    "rehearsal-level": (
        (*TEST, "-p", "wizc", "--test", "corpus", "--features", "rehearsal-level"),
        (*TEST, "-p", "wizc", "--test", "differential", "--features", "rehearsal-level", "--", "migration::"),
        (*TEST, "-p", "wzi", "--features", "rehearsal-level"),
    ),
    "actionlint": (("actionlint",),),
    "wasm": (
        ("cargo", "clippy", "--locked", "--profile", "fuzz", "-p", "wizc", "--target", "wasm32-unknown-unknown", "--", "-D", "warnings"),
    ),
    "portable-runtime": (
        ("cargo", "check", "-p", "wizrt", "-p", "wizrt-target-witness", "--target", "x86_64-unknown-none", "--locked"),
        ("cargo", "check", "--workspace", "--target", "x86_64-pc-windows-msvc", "--locked"),
    ),
    "seam": ((sys.executable, "scripts/os_handoff_gate.py"),),
    "corpus": (RELEASE_WZI, examples_check, reproducible_artifact),
    "standalone": (RELEASE_WZI, standalone),
    "runtime-bench": ((sys.executable, "benchmarks/run.py", "runtime", "--time", "--any-load"),),
    "package": (
        ("cargo", "package", "--locked", *(flag for crate in PUBLISHED for flag in ("-p", crate))),
        licence_texts,
    ),
    "security": (
        ("cargo", "audit", "--deny", "warnings"),
    ),
    "site": (
        AGENT_REFERENCE,
        RELEASE_WZI,
        ("pnpm", "--dir", "site", "install", "--frozen-lockfile"),
        ("pnpm", "--dir", "site", "format:check"),
        ("pnpm", "--dir", "site", "check"),
        ("pnpm", "--dir", "site", "build"),
        ("pnpm", "--dir", "site", "examples:verify"),
        ("pnpm", "--dir", "editors/vscode", "install", "--frozen-lockfile"),
        ("pnpm", "--dir", "editors/vscode", "check"),
        wrangler_dry_run,
    ),
    "identity": (identity,),
    "published-site": (
        ("pnpm", "--dir", "site", "docs:snapshots:retain", "--", "--origin", SITE_ENV["SITE_URL"]),
        ("pnpm", "--dir", "site", "docs:machine:check"),
        wrangler_dry_run,
    ),
}


def shown(step: Step) -> str:
    return " ".join(step) if isinstance(step, tuple) else step.__name__


PY = sys.executable
DEFAULT_OUT = Path.home() / "wizzy-nightly"
BENCH_OUT = Path.home() / "wizzy-bench"
SUITES = ("runtime", "memory", "compiler")


def algorithms(root: Path) -> str | None:
    command = [PY, "evals/leetcode/compare.py", "--wzi", str(release_wzi()), "--output", str(OUT / "algorithms.json")]
    return "the algorithm comparison failed" if run(command, root).returncode else None


def migration(root: Path) -> str | None:
    OUT.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(prefix="wizzy-migration-") as directory:
        for frontend in ("stage0", "wizzy"):
            staged = Path(directory) / frontend
            evidence = Path(directory) / f"migration-{frontend}"
            build = [PY, "scripts/toolchain.py", str(staged), "--frontend", frontend, "--rehearsal-level"]
            if run(build, root).returncode:
                return f"could not stage the {frontend} rehearsal toolchain"
            result = run([
                PY, "scripts/rehearse_migration.py", "--wzi", str(staged / "bin" / f"wzi{EXE}"),
                "--resolutions", "scripts/byte-count.patch", "--out", str(evidence),
            ], root)
            if evidence.exists():
                shutil.make_archive(str(OUT / evidence.name), "gztar", evidence)
            if result.returncode:
                return f"the {frontend} migration failed"
    return None


def tool_frontends(root: Path) -> str | None:
    if sys.platform != "linux":
        if run([*RELEASE_WZI, "-p", "wizhost"], root).returncode:
            return "failed to build the reference frontend"
        if run([PY, "compiler/test_tool_frontends.py", str(release_wzi())], root).returncode:
            return "a tool frontend session differs"
        return None
    with TemporaryDirectory(prefix="wizzy-frontends-") as directory:
        staged = Path(directory) / "toolchain"
        seed = staged / "bin" / f"wzi{EXE}"
        first = Path(directory) / f"A{EXE}"
        if run([PY, "scripts/toolchain.py", str(staged)], root).returncode:
            return "failed to stage the reference toolchain"
        if run([str(seed), "build", "--offline", "--output", str(first)], root / "compiler").returncode:
            return "failed to build the Wizzy compiler"
        if run([PY, "compiler/test_tool_frontends.py", str(seed), "--compiler", str(first)], root).returncode:
            return "a tool frontend session differs"
    return None


def staged_wizzy(root: Path) -> str | None:
    """The toolchain a release ships, whose `wzi` the Wizzy compiler built, checks its own source and passes the gates."""
    with TemporaryDirectory(prefix="wizzy-staged-") as directory:
        toolchain = Path(directory) / "toolchain"
        for step in (
            (PY, "scripts/toolchain.py", str(toolchain), "--frontend", "wizzy"),
            (str(toolchain / "bin" / "wzi"), "check", "--deny-warnings", "compiler"),
            *frontend_gates(toolchain),
        ):
            print(f"$ {shown(step)}", flush=True)
            if run_step(step):
                return f"failed: {shown(step)}"
    return None


def sweep(*names: str) -> Command:
    return (*TEST, "-p", "wizc", "--test", "corpus", "--", "--ignored", *names)


# The sanitizer and Miri jobs need nightly features; the channel is pinned by date so a manifest
# names the compiler that produced it, and moving it is a change of its own.
NIGHTLY = "+nightly-2026-09-01"

# The native tier places its stack floor by a local's address, which the sanitizer's fake
# stack for use-after-return would move off the thread's stack, so that check is off.
# `wizzy_asan` poisons the heap's pooled blocks, the manual poisoning AddressSanitizer
# documents for a pooling allocator (Serebryany et al., USENIX ATC 2012).
ASAN_ENV = (
    "RUSTFLAGS=-Zsanitizer=address --cfg wizzy_asan",
    "ASAN_OPTIONS=detect_leaks=1:detect_stack_use_after_return=0",
)

ASAN_CORPUS: Command = (
    "cargo", NIGHTLY, "test", "-Zbuild-std", "--target", "x86_64-unknown-linux-gnu",
    "-p", "wizc", "--locked", "--profile", "fuzz", "--test", "corpus",
)
ASAN: tuple[Command, ...] = (
    ("env", *ASAN_ENV, *ASAN_CORPUS),
    ("env", *ASAN_ENV, *ASAN_CORPUS[:-1], "differential"),
)

# Exercise the counted objects and their cleanup directly, without entering generated code.
MIRI_TEST: Command = (
    "cargo", NIGHTLY, "miri", "test", "-p", "wizgen", "--test", "object", "--locked",
    "--", "--exact", "--nocapture", "a_refused_copy_preserves_owners_and_closes_nested_resources_newest_first",
    "a_bridged_call_converts_its_values_and_closes_them_when_one_is_refused",
)
MIRI: tuple[Command, ...] = (
    ("cargo", NIGHTLY, "miri", "setup"),
    MIRI_TEST,
    ("env", "MIRIFLAGS=-Zmiri-tree-borrows", *MIRI_TEST),
)

DEEP: dict[str, tuple[Step, ...]] = {
    "algorithms": (RELEASE_WZI, algorithms),
    "migration": (migration,),
    "sanitizers": (*ASAN, *MIRI),
    "images": (
        (*TEST, "-p", "wizc", "--lib", "--", "vm::verify::"),
        (*TEST, "-p", "wizards-ink-fuzz", "--lib", "--", "every_target_holds_its_invariant_on_its_seeds_and_regressions"),
        sweep("every_program_compiles_to_one_image", "every_program_runs_alike_from_its_image"),
    ),
    "schedules": (sweep("every_concurrent_program_holds_under_pct_schedules", "every_schedule_of_a_law_program", "--nocapture"),),
    "oracle": (sweep("every_covered_program_agrees_with_the_oracle", "every_schedule_of_a_law_program", "--nocapture"),),
    "syntax-stage": (sweep("every_input_lexes_parses_and_formats_alike"),),
    "outline-stage": (sweep("every_input_outlines_alike"),),
    "declare-stage": (sweep("every_input_declares_alike"),),
    "bodies-stage": (sweep("every_input_types_its_bodies_alike"),),
    "rules": (sweep("every_rule_violation_is_refused_with_its_code"),),
    "frontends": (tool_frontends,),
    "seam": ((PY, "scripts/os_handoff_gate.py"),),
    "packages": (
        (*TEST, "-p", "wizc", "--test", "packages", "--test", "package_interop"),
        (*TEST, "-p", "wzi", "--test", "packages", "--test", "package_interop", "--test", "package_diff", "--test", "supply_chain"),
    ),
    "portable-runtime": JOBS["portable-runtime"],
    "staged-wizzy": (staged_wizzy,),
    # A release builds the site with a version, which the public documentation build refuses, so CI's `site` job leaves it out.
    "site": (
        *JOBS["site"],
        ("env", "SITE_PUBLIC=docs", "pnpm", "--dir", "site", "build"),
        ("env", "SITE_PUBLIC=docs", "pnpm", "--dir", "site", "links:internal"),
    ),
}

STAGES = ("syntax-stage", "outline-stage", "declare-stage", "bodies-stage")

# Which deep checks a changed path needs. A pattern is an fnmatch glob whose `*` crosses `/`, so
# `crates/wizgen/*` is the whole crate and `.../syntax*` is the module file and its directory.
# A changed Rust file with an `unsafe` block, function or impl also needs the sanitizers.
PATHS: tuple[tuple[str, tuple[str, ...]], ...] = (
    ("crates/wizexec/src/compiled*", ("sanitizers",)),
    ("crates/wizexec/src/foreign*", ("sanitizers",)),
    ("crates/wizexec/src/interp/heap.rs", ("sanitizers",)),
    ("crates/wizgen/*", ("sanitizers",)),
    ("crates/wizrt/*", ("sanitizers",)),
    ("crates/wizir/src/image*", ("images",)),
    ("crates/wizir/src/code*", ("images",)),
    ("crates/wizir/src/instructions.toml", ("images",)),
    ("crates/wizir/src/types.rs", ("images",)),
    ("crates/wizir/src/verify*", ("images",)),
    ("crates/wizir/build.rs", ("images",)),
    ("crates/wizc/src/vm/verify*", ("images",)),
    ("crates/wizc/src/vm/compile*", ("images",)),
    ("crates/wizc/src/vm/checked_image.rs", ("images",)),
    ("crates/wizc/src/lower*", ("images",)),
    ("crates/wizc/src/mono*", ("images",)),
    ("compiler/src/lower*.wzi", ("images",)),
    ("compiler/src/wirm.wzi", ("images",)),
    ("compiler/src/image.wzi", ("images",)),
    ("compiler/src/instructions.wzi", ("images",)),
    ("compiler/src/layout.wzi", ("images",)),
    ("crates/wizvm/src/scheduler.rs", ("schedules",)),
    ("crates/wizvm/src/channels.rs", ("schedules",)),
    ("crates/wizvm/src/tasks.rs", ("schedules",)),
    ("crates/wizvm/src/supervise.rs", ("schedules",)),
    ("crates/wizexec/src/compiled/tasks.rs", ("schedules",)),
    ("crates/wizexec/src/compiled/scheduler*", ("schedules",)),
    ("crates/wizexec/src/compiled/channel.rs", ("schedules",)),
    ("crates/wizexec/src/compiled/fiber.rs", ("schedules",)),
    ("crates/wizexec/src/compiled/start.rs", ("schedules",)),
    ("crates/wizcore/*", ("oracle",)),
    ("crates/wizc/src/syntax*", ("syntax-stage",)),
    ("crates/wizc/src/fmt*", ("syntax-stage",)),
    ("crates/wizc/src/check*", ("declare-stage", "bodies-stage", "rules")),
    ("crates/wizir/src/language.toml", STAGES),
    ("compiler/src/main.wzi", (*STAGES, "frontends")),
    ("compiler/src/query*.wzi", ("frontends",)),
    ("compiler/src/tool_*.wzi", ("frontends",)),
    ("compiler/src/lsp_*.wzi", ("frontends",)),
    ("compiler/test_tool_frontends.py", ("frontends",)),
    ("compiler/frontends.json", ("frontends",)),
    ("compiler/src/dump.wzi", STAGES),
    ("compiler/src/language.wzi", STAGES),
    ("compiler/src/utf8.wzi", ("syntax-stage",)),
    ("compiler/src/token.wzi", ("syntax-stage",)),
    ("compiler/src/lexer.wzi", ("syntax-stage",)),
    ("compiler/src/tree.wzi", ("syntax-stage",)),
    ("compiler/src/syntax.wzi", ("syntax-stage",)),
    ("compiler/src/parse*.wzi", ("syntax-stage",)),
    ("compiler/src/format*.wzi", ("syntax-stage",)),
    ("compiler/src/outline.wzi", ("outline-stage",)),
    ("compiler/src/declare.wzi", ("declare-stage",)),
    ("compiler/src/names.wzi", ("declare-stage",)),
    ("compiler/src/resolve.wzi", ("declare-stage",)),
    ("compiler/src/world.wzi", ("declare-stage",)),
    ("compiler/src/types.wzi", ("declare-stage",)),
    ("compiler/src/traits.wzi", ("declare-stage",)),
    ("compiler/src/foreign*.wzi", ("declare-stage", "bodies-stage", "images")),
    ("compiler/src/generated.wzi", ("declare-stage", "bodies-stage", "images")),
    ("compiler/src/ownership_flow.wzi", ("bodies-stage", "images")),
    ("compiler/src/effects.wzi", ("bodies-stage", "images")),
    ("compiler/src/linear*.wzi", ("bodies-stage", "images")),
    ("compiler/src/surface.wzi", ("declare-stage",)),
    ("compiler/src/bodies.wzi", ("bodies-stage",)),
    ("compiler/src/infer.wzi", ("bodies-stage",)),
    ("compiler/src/typed.wzi", ("bodies-stage",)),
    ("compiler/src/entail.wzi", ("bodies-stage",)),
    ("compiler/src/exhaust.wzi", ("bodies-stage",)),
    ("compiler/src/inhabited.wzi", ("bodies-stage",)),
    ("crates/wzi/src/*", ("frontends",)),
    ("crates/wizc/src/api*", ("frontends",)),
    ("crates/wizc/src/service*", ("frontends",)),
    ("crates/wizhost/*", ("frontends", "staged-wizzy")),
    ("crates/wizbin*", ("staged-wizzy",)),
    ("compiler/src/*", ("staged-wizzy",)),
    ("scripts/toolchain.py", ("staged-wizzy",)),
    ("crates/*.rs", ("portable-runtime",)),
    ("Cargo.lock", ("portable-runtime",)),
    ("Cargo.toml", ("seam", "portable-runtime")),
    ("crates/*/Cargo.toml", ("seam", "portable-runtime")),
    ("site/*", ("site",)),
    ("examples/site/*", ("site",)),
    ("editors/vscode/*", ("site",)),
    ("*.md", ("site",)),
    ("crates/wizc/src/package*", ("packages",)),
    ("crates/wizexec/src/package.rs", ("packages",)),
    ("crates/wizhost/src/registry.rs", ("packages",)),
    ("crates/wizhost/src/bin/wizfiles/registry.rs", ("packages",)),
    ("crates/wizhost/src/trees.rs", ("packages",)),
    ("crates/wizhost/src/plugin.rs", ("packages",)),
    ("crates/wizc/src/project*", ("packages",)),
    ("crates/wzi/src/package*", ("packages",)),
    ("compiler/src/manifest.wzi", ("packages",)),
    ("compiler/src/registry.wzi", ("packages",)),
    ("compiler/src/lock.wzi", ("packages",)),
    ("compiler/src/toml.wzi", ("packages",)),
    ("compiler/src/loader.wzi", ("packages",)),
)
UNSAFE = re.compile(r"\bunsafe\s+(\{|fn\b|impl\b|extern\b)")

LAND: tuple[Step, ...] = (
    *JOBS["format"],
    *JOBS["lint"],
    *JOBS["wasm"],
    AGENT_REFERENCE,
    *JOBS["test"],
)

SOAK = (*TEST, "--workspace", "--", "--ignored")
LINKED_EXECUTABLES = "every_executable_behaves_as_the_vm"
LINKED_COMPONENT = "standalone_component_uses_its_locked_artifact"
# The soaks whose native code comes from the compiler under test; `generations` holds its images to the engine
# settings, the schedules and the oracle.
IMAGE_SOAKS = (
    ("corpus", "emi::every_program_runs_alike_without_code_its_run_never_reaches"),
    ("corpus", "every_slow_benchmark_behaves_as_recorded"),
    ("differential", "a_long_soak_finds_nothing_either"),
    ("differential", "native_regions_agree_on_a_larger_generated_corpus"),
    ("metamorphic", "every_relation_holds_over_the_full_population"),
)
BOOTSTRAP = "frontend::bootstrap::the_compiler_reproduces_its_image_and_executable"
GENERATIONS = "frontend::bootstrap::retained_generations_compare_corpus"

# The soak sweeps the corpus under engine settings that must not change a program (Csmith,
# PLDI 2011; wasmtime's differential fuzzing), under PCT schedules (Burckhardt et al.,
# ASPLOS 2010), with unreached statements deleted (EMI, Le et al., PLDI 2014) and with rule
# violations written in (Hephaestus, Chaliasos et al., PLDI 2022).
# `sweeps` runs the ignored tests whose name holds SWEPT and `soak` all the others, so together they run every one.
SWEPT = "every_"
STAGED_TESTS = tuple(
    word for name in (LINKED_EXECUTABLES, LINKED_COMPONENT, BOOTSTRAP, GENERATIONS) for word in ("--skip", name)
)


# A job that writes files takes the retained evidence directory and the run's temporary one, whose toolchain and
# bootstrap the jobs of one run share.
def staged(temporary: Path) -> tuple[Path, tuple[Command, ...]]:
    toolchain = temporary / "toolchain"
    stage = (PY, "scripts/toolchain.py", str(toolchain), "--frontend", "wizzy")
    return toolchain, () if toolchain.exists() else (stage,)


def bootstrapped(evidence: Path, temporary: Path) -> tuple[Path, tuple[Command, ...]]:
    if (evidence / "bootstrap" / "manifest.json").is_file():
        return evidence / "bootstrap", ()
    out = temporary / "bootstrap"
    built = (out / "manifest.json").is_file()
    return out, () if built else ((PY, "scripts/verify.py", "bootstrap", "--out", str(out)),)


def soak_job(_: Path, temporary: Path) -> tuple[Command, ...]:
    toolchain, stage = staged(temporary)
    executables = (
        "env", f"WIZZY_TOOLCHAIN={toolchain}", *SOAK, "--exact", LINKED_EXECUTABLES, "--nocapture",
    )
    images = tuple(
        (*TEST, "-p", "wizc", "--test", target, "--", "--ignored", "--exact", name) for target, name in IMAGE_SOAKS
    )
    return (
        (*SOAK, "--skip", SWEPT, *STAGED_TESTS, "--nocapture"),
        *stage,
        executables,
        (*TEST, "-p", "wizc", "--test", "differential", "--features", "rehearsal-level", "--", "--ignored", "migration::"),
        *(on_frontend(toolchain, command) for command in (executables, *images)),
    )


def gates_job(_: Path, temporary: Path) -> tuple[Command, ...]:
    toolchain, stage = staged(temporary)
    return (*stage, *frontend_gates(toolchain))


def mutants_job(evidence: Path, temporary: Path) -> tuple[Command, ...]:
    toolchain, stage = staged(temporary)
    return (*stage, image_mutants(toolchain, 3000, evidence / "mutants"))


def fuzz_job(_: Path, temporary: Path) -> tuple[Command, ...]:
    toolchain, stage = staged(temporary)
    jobs = str(min(8, os.cpu_count() or 1))
    return (*stage, on_frontend(toolchain, (PY, "scripts/fuzz_matrix.py", "--jobs", jobs, "--seconds-per-target", "3000")))


def bootstrap_job(evidence: Path, _: Path) -> tuple[Command, ...]:
    out = str(evidence / "bootstrap")
    return (
        (PY, "scripts/verify.py", "bootstrap", "--out", out),
        (PY, "scripts/verify.py", "generations", out),
    )


# Under the sanitizer the comparison runs in parts, to stay inside a hosted runner's six hours.
ASAN_PARTS = 6


def sanitized_part(part: int, evidence: Path, temporary: Path) -> tuple[Command, ...]:
    out, build = bootstrapped(evidence, temporary)
    return (*build, (PY, "scripts/verify.py", "generations", str(out), "--asan", "--part", f"{part}/{ASAN_PARTS}"))


def seed_job(evidence: Path, temporary: Path) -> tuple[Command, ...]:
    out, build = bootstrapped(evidence, temporary)
    return (*build, (
        PY, "scripts/verify.py", "seed", "--against", str(out / "manifest.json"),
        "--work", str(temporary), "--out", str(evidence / "seed"),
    ))


SANITIZED = {f"bootstrap-asan-{part}": functools.partial(sanitized_part, part) for part in range(1, ASAN_PARTS + 1)}

NIGHT: dict[str, tuple[Command, ...] | Callable[[Path, Path], tuple[Command, ...]]] = {
    "fuzz": fuzz_job,
    "sweeps": ((*SOAK, SWEPT, *STAGED_TESTS, "--nocapture"),),
    "soak": soak_job,
    "gates": gates_job,
    "mutants": mutants_job,
    "bootstrap": bootstrap_job,
    **SANITIZED,
    "seed": seed_job,
    "asan": ASAN,
    "miri": MIRI,
    "compiler-memory": ((PY, "scripts/compiler_memory_gate.py"),),
    "bench": tuple((PY, "benchmarks/run.py", suite, "--time", "--out", str(BENCH_OUT)) for suite in SUITES),
}

# ADR-0225 item 1, in its order, with the jobs of the night that decide each check. A sanitized part checks no
# coverage floor, so every check but the sanitizer's own rests on the whole comparison in `bootstrap`.
FIXED_POINT_CHECKS = (
    ("images B and C are byte-identical", ("bootstrap",)),
    ("executables B and C are byte-identical from two directories, their images also under two schedule seeds",
     ("bootstrap",)),
    ("two stage 0 builds of A are byte-identical", ("bootstrap",)),
    ("A, B and C agree with each other and with stage 0 over the corpus", ("bootstrap", "gates")),
    ("the compiler's image on the VM and the native compiler agree over the corpus", ("bootstrap",)),
    ("every image A and B write passes the verifier", ("bootstrap",)),
    ("mutants of B's images that the verifier accepts end alike on both engines", ("mutants",)),
    ("the setting and schedule sweeps, the executable, unreached-code, generated-program and slow benchmark soaks "
     "and the image fuzz target pass on B's images, and the other soaks and fuzz targets on stage 0's",
     ("bootstrap", "sweeps", "soak", "fuzz")),
    ("the LeetCode, Are We Fast Yet and Core oracle programs pass when B compiles them", ("bootstrap",)),
    ("AddressSanitizer passes over the corpus native B compiled", tuple(SANITIZED)),
    ("another workflow run reproduces the night's seed inputs and retained bootstrap",
     ("seed",)),
)

RETAIN: dict[str, tuple[str, tuple[str, ...]]] = {
    "compiler-memory": ("target/compiler-memory-gate", ("*.json",)),
    "fuzz": (
        "target/fuzz-matrix",
        (
            "execution.json",
            "targets/*/afl-output/default/fuzzer_stats",
            "targets/*/afl-output/default/crashes/id*",
            "targets/*/afl-output/default/hangs/id*",
        ),
    ),
}

# A benchmark needs a quiet named machine (ADR-0171).
HOSTED_NIGHT = tuple(name for name in NIGHT if name != "bench")
FIXED_POINT = tuple(name for name in NIGHT if any(name in names for _, names in FIXED_POINT_CHECKS))
GROUPS = {"night": HOSTED_NIGHT, "fixed-point": FIXED_POINT}
HOSTED = ("changed", "land", *GROUPS, *DEEP, *HOSTED_NIGHT)

PASSED = re.compile(r"^test result: (?:ok|FAILED)\. (\d+) passed;", re.MULTILINE)
CUSTOM_PASSED = re.compile(r"^test \S+ \.\.\. ok$", re.MULTILINE)
FAILURE_LINE = re.compile(r"panicked|FAILED|^failures:|^error|^test result: FAILED|timed out|AddressSanitizer|Undefined Behavior")


class VerifyError(Exception):
    """The repository state could not be read, or a night cannot bind its evidence to a revision."""


def git(*args: str) -> str:
    done = subprocess.run(["git", *args], cwd=ROOT, capture_output=True, text=True)
    if done.returncode != 0:
        raise VerifyError(f"git {' '.join(args)}: {done.stderr.strip()}")
    return done.stdout.strip()


def changed_paths(since: str) -> list[str]:
    base = git("merge-base", since, "HEAD")
    tracked = git("diff", "--name-only", "-z", base).split("\0")
    untracked = git("ls-files", "--others", "--exclude-standard", "-z").split("\0")
    return sorted({path for path in tracked + untracked if path})


def has_unsafe(path: str) -> bool:
    file = ROOT / path
    return path.startswith("crates/") and path.endswith(".rs") and file.is_file() and bool(
        UNSAFE.search(file.read_text(encoding="utf-8", errors="replace"))
    )


def deep_checks(paths: list[str]) -> dict[str, list[str]]:
    """Each deep check the paths need, with the paths that need it, in `DEEP`'s order."""
    reasons: dict[str, list[str]] = {}
    for path in paths:
        for pattern, names in PATHS:
            if fnmatch.fnmatchcase(path, pattern):
                for name in names:
                    reasons.setdefault(name, []).append(path)
        if has_unsafe(path):
            reasons.setdefault("sanitizers", []).append(path)
    return {name: sorted(set(reasons[name])) for name in DEEP if name in reasons}


def runs_tests(step: Step) -> bool:
    return isinstance(step, tuple) and "cargo" in step and "test" in step


def tests_ran(output: str) -> int:
    text = re.sub(r"\x1b\[[0-9;]*m", "", output)
    summaries = PASSED.findall(text)
    if summaries:
        return sum(map(int, summaries))
    # Custom harnesses print test lines without libtest's final summary.
    return len(CUSTOM_PASSED.findall(text))


def run_step(step: Step) -> int:
    """A cargo test step that ran no test fails: a check that selects nothing has checked nothing."""
    if not isinstance(step, tuple):
        failure = step(ROOT)
        if failure is not None:
            print(f"{step.__name__}: {failure}", file=sys.stderr)
        return 0 if failure is None else 1
    env = {**SITE_ENV, **os.environ}
    resolved = shutil.which(step[0], path=env.get("PATH")) or step[0]
    child = subprocess.Popen(
        [resolved, *step[1:]], cwd=ROOT, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
        text=True, errors="replace",
    )
    seen = []
    for line in child.stdout:
        print(line, end="", flush=True)
        seen.append(line)
    code = child.wait()
    if code == 0 and runs_tests(step) and tests_ran("".join(seen)) == 0:
        print("ran no test", file=sys.stderr)
        return 1
    return code


def require_unfiltered() -> None:
    for name in ("WIZZY_CASES", "WIZZY_PART", "WIZZY_COMPILER", "WIZZY_BLESS", "WIZZY_FRONTEND"):
        if name in os.environ:
            raise VerifyError(f"{name} is set; unset it for an unfiltered verification")


def execute(label: str, plan: tuple[Step, ...], *, after_step: Callable[[], None] | None = None) -> int:
    failed = 0
    for step in plan:
        print(f"$ {shown(step)}", flush=True)
        try:
            code = run_step(step)
            if after_step is not None:
                after_step()
        except KeyboardInterrupt:
            print(f"{label}: interrupted", file=sys.stderr)
            return 130
        if code != 0:
            failed += 1
            print(f"{label}: failed ({code}): {shown(step)}", file=sys.stderr)
    if failed:
        return 1
    print(f"{label}: pass ({len(plan)} checks)")
    return 0


def changed(args: argparse.Namespace) -> int:
    paths = args.paths or changed_paths(args.since)
    needed = deep_checks(paths)
    plan = tuple(dict.fromkeys(step for name in needed for step in DEEP[name]))
    print(f"{len(paths)} changed path(s); deep checks: {', '.join(needed) or 'none'}")
    for name, why in needed.items():
        listed = ", ".join(why[:4]) + (f" and {len(why) - 4} more" if len(why) > 4 else "")
        print(f"  {name}: {listed}")
    if args.dry or not plan:
        for step in plan:
            print(shown(step))
        return 0
    require_unfiltered()
    return execute("changed", plan)


def plan(args: argparse.Namespace) -> int:
    chosen: dict[str, str] = {}
    for name in args.checks:
        if name == "changed":
            paths = changed_paths(args.since)
            if not paths:
                raise VerifyError(f"nothing changed since {args.since}; name the checks or another --since")
            named = tuple(deep_checks(paths))
            print(f"{len(paths)} changed path(s); deep checks: {', '.join(named) or 'none'}", file=sys.stderr)
        else:
            named = GROUPS.get(name, (name,))
        for check in named:
            chosen[check] = "land" if check == "land" else f"{'deep' if check in DEEP else 'night'} --job {check}"
    if not chosen:
        raise VerifyError("no check to run: the changed paths need no deep check")
    print(json.dumps([{"check": check, "command": command} for check, command in chosen.items()]))
    return 0


def linked_component(toolchain: Path) -> Command:
    return (
        "env", f"WIZZY_TOOLCHAIN={toolchain}", *TEST, "-p", "wizc", "--test", "component",
        "--", "--ignored", "--exact", LINKED_COMPONENT, "--nocapture",
    )


def on_frontend(toolchain: Path, command: Command) -> Command:
    """The command with the compiler installed in a staged toolchain, not stage 0, making its images."""
    return ("env", f"WIZZY_FRONTEND={toolchain}", *command)


# Programs whose images hold what the `wirm_image` seeds lack: tasks, channels, linear values, dictionaries and closures.
MUTANT_SOURCES = (
    "examples/v0.1/errors.wzi", "examples/v0.1/inout.wzi", "examples/v0.1/strings.wzi",
    "examples/v0.2/concurrency.wzi", "examples/v0.2/resources.wzi", "examples/v0.2/traits.wzi",
    "crates/wizc/tests/programs/core/a_failing_close_never_closes_its_own_argument_again.wzi",
)


def image_mutants(toolchain: Path, seconds: int, findings: Path | None = None) -> Command:
    # A mutant can ask for more memory than the machine has, which must end this step alone.
    output = ("env", f"WIZZY_MUTANT_FINDINGS={findings.resolve()}") if findings is not None else ()
    return on_frontend(toolchain, (
        *output,
        "prlimit", f"--data={3 << 30}",
        "cargo", "run", "--manifest-path", "fuzz/Cargo.toml", "--locked", "--profile", "fuzz", "--features", "type-oracle",
        "--example", "image_mutants", "--", str(seconds), git("rev-parse", "HEAD")[:16], *MUTANT_SOURCES,
    ))


def frontend_gates(toolchain: Path) -> tuple[Command, ...]:
    tests = (
        (*TEST, "-p", "wzi", "--test", "*"),
        (*TEST, "-p", "wizc", "--test", "native_binding", "--test", "component", "--test", "package_interop"),
        linked_component(toolchain),
    )
    return tuple(on_frontend(toolchain, command) for command in tests)


def gates(args: argparse.Namespace) -> int:
    toolchain = args.toolchain.resolve()
    plan = (*frontend_gates(toolchain), image_mutants(toolchain, 120))
    if args.dry:
        for step in plan:
            print(shown(step))
        return 0
    require_unfiltered()
    return execute("gates", plan)


def bootstrap(args: argparse.Namespace) -> int:
    out = args.out.resolve()
    if out.is_relative_to(ROOT / "compiler"):
        raise VerifyError("the bootstrap directory must be outside the compiler package")
    toolchain = out / "toolchain"
    stage = (PY, "scripts/toolchain.py", str(toolchain))
    probes = [stage, linked_component(toolchain)]
    if sys.platform == "linux":
        probes.append((PY, "scripts/test_native_signals.py", str(toolchain / "bin" / "wzi")))
    compare = (
        "env", f"WIZZY_TOOLCHAIN={toolchain}", f"WIZZY_BOOTSTRAP={out / 'builds'}",
        *TEST, "--workspace", "--test", "corpus",
        "--", "--ignored", "--exact", BOOTSTRAP, "--nocapture",
    )
    probes.append(compare)
    if args.dry:
        for step in probes:
            print(shown(step))
        if args.against:
            print(f"compare with {args.against}")
        return 0
    require_unfiltered()
    if out.exists():
        raise VerifyError(f"{out} already exists; choose a new directory")
    try:
        reference = bootstrap_artifacts.expected(args.against) if args.against else None
    except (OSError, ValueError) as error:
        raise VerifyError(str(error)) from error
    try:
        source = bootstrap_artifacts.provenance()
        bootstrap_artifacts.capture_inputs(out)
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        raise VerifyError(str(error)) from error
    for step in probes:
        print(f"$ {shown(step)}", flush=True)
        try:
            code = run_step(step)
        except KeyboardInterrupt:
            return 130
        if code:
            return code
    try:
        bootstrap_artifacts.record(out, source, reference)
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        raise VerifyError(str(error)) from error
    print("bootstrap: pass")
    return 0


def generations(args: argparse.Namespace) -> int:
    out = args.retained.resolve()
    runner = (
        (*ASAN_ENV, *ASAN_CORPUS) if args.asan
        else (*TEST, "--workspace", "--test", "corpus")
    )
    part = (f"WIZZY_PART={args.part}",) if args.part else ()
    compare = (
        "env", f"WIZZY_BOOTSTRAP={out / 'builds'}", *part, *runner,
        "--", "--ignored", "--exact", GENERATIONS, "--nocapture",
    )
    host = out / "toolchain" / "bin" / f"wzi{bootstrap_artifacts.EXE}"
    frontends = tuple(
        (PY, "compiler/test_tool_frontends.py", str(host), "--compiler",
         str(out / "builds" / directory / f"{stage}{bootstrap_artifacts.EXE}"))
        for directory, stage in (("first", "A"), ("first", "B"), ("second", "C"))
    )
    plan = (compare,) if args.part else (*frontends, compare)
    if args.dry:
        for step in plan:
            print(shown(step))
        return 0
    require_unfiltered()
    try:
        manifest = bootstrap_artifacts.verify_retained(out)

        def recheck() -> None:
            bootstrap_artifacts.verify_retained(out, manifest)

        return execute("generations", plan, after_step=recheck)
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        raise VerifyError(str(error)) from error


def replay_seed(args: argparse.Namespace) -> int:
    work = args.work or args.out.resolve().parent
    if args.dry:
        print(f"collect the source, crates and Rust installers of {args.against or 'HEAD'}")
        print(f"rebuild its bootstrap offline and keep the two records in {args.out}")
        return 0
    require_unfiltered()
    if args.out.exists():
        raise VerifyError(f"{args.out} already exists; choose a new directory")
    args.out.parent.mkdir(parents=True, exist_ok=True)
    try:
        seed.refuse_cargo_config(work / args.out.name)
        revision, reference = "HEAD", None
        if args.against:
            revision = bootstrap_artifacts.read_manifest(args.against)["source"]["revision"]
            reference = seed.PinnedManifest(args.against, seed.digest(args.against))
        with TemporaryDirectory(prefix="wizzy-seed-", dir=work) as temporary:
            inputs, rebuilt = Path(temporary) / "inputs", Path(temporary) / "replay"
            seed_inputs.collect(inputs, revision)
            manifest = inputs / "seed.json"
            seed.replay(manifest, rebuilt, reference, manifest_sha256=seed.digest(manifest), hops=[], record=None)
            args.out.mkdir()
            shutil.copyfile(manifest, args.out / "seed.json")
            shutil.copyfile(rebuilt / "replay.json", args.out / "replay.json")
    except (OSError, ValueError, KeyError, tarfile.TarError, subprocess.CalledProcessError) as error:
        raise VerifyError(f"seed: {error}") from error
    print("seed: pass")
    return 0


def land(args: argparse.Namespace) -> int:
    if args.dry:
        for step in LAND:
            print(shown(step))
        return 0
    require_unfiltered()
    return execute("land", LAND)


def named_jobs(args: argparse.Namespace) -> int:
    plan = tuple(step for job in args.job for step in args.table[job])
    if args.dry:
        for step in plan:
            print(shown(step))
        return 0
    if any(runs_tests(step) for step in plan):
        require_unfiltered()
    return execute(",".join(args.job), plan)


def version(argv: Command) -> str:
    try:
        done = subprocess.run(argv, capture_output=True, text=True, timeout=60)
    except (OSError, subprocess.SubprocessError) as error:
        return f"unavailable: {error}"
    return (done.stdout or done.stderr).strip()


def run_command(argv: Command, log: Path, timeout: float) -> str | int:
    """The exit code, or "timeout" after the whole process group is killed."""
    resolved = shutil.which(argv[0]) or argv[0]
    with open(log, "wb") as out:
        child = subprocess.Popen(
            [resolved, *argv[1:]],
            cwd=ROOT,
            stdin=subprocess.DEVNULL,
            stdout=out,
            stderr=subprocess.STDOUT,
            start_new_session=True,
        )
        previous = signal.signal(signal.SIGTERM, signal.default_int_handler)
        try:
            return child.wait(timeout=timeout)
        except subprocess.TimeoutExpired:
            kill(child)
            return "timeout"
        except BaseException:
            kill(child)
            raise
        finally:
            signal.signal(signal.SIGTERM, previous)


def kill(child: subprocess.Popen) -> None:
    try:
        os.killpg(child.pid, signal.SIGKILL)
    except ProcessLookupError:
        pass
    child.wait()


def retained(job: str) -> list[Path]:
    if job not in RETAIN:
        return []
    source, patterns = RETAIN[job]
    return [path for pattern in patterns for path in sorted((ROOT / source).glob(pattern)) if path.is_file()]


def retain(job: str, out: Path, revision: str) -> None:
    if job == "bench":
        for suite in SUITES:
            record = BENCH_OUT / revision / f"{suite}.json"
            if record.is_file():
                (out / "bench").mkdir(exist_ok=True)
                shutil.copyfile(record, out / "bench" / record.name)
    if job not in RETAIN:
        return
    base = ROOT / RETAIN[job][0]
    for path in retained(job):
        target = out / job / path.relative_to(base)
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(path, target)


def write_manifest(out: Path, manifest: dict) -> None:
    manifest["files"] = {
        path.relative_to(out).as_posix(): bootstrap_artifacts.fingerprint(path)["sha256"]
        for path in sorted(out.rglob("*"))
        if path.is_file() and path != out / "manifest.json"
    }
    with open(out / "manifest.json", "w", encoding="utf-8", newline="\n") as file:
        file.write(json.dumps(manifest, indent=2, sort_keys=True) + "\n")


def previous_night(out_base: Path, label: str) -> Path | None:
    nights = []
    for path in out_base.glob("*/manifest.json"):
        if path.parent.name == label:
            continue
        manifest = json.loads(path.read_text(encoding="utf-8"))
        if manifest.get("kind") == "night" and "finished" in manifest:
            nights.append((manifest["finished"], path.parent))
    return max(nights, default=(None, None))[1]


def bench_table(out: Path, previous: Path | None) -> list[str]:
    if previous is None or not (out / "bench").is_dir():
        return []
    spec = importlib.util.spec_from_file_location("bench_run", ROOT / "benchmarks" / "run.py")
    bench = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(bench)
    rows = []
    for record in sorted((out / "bench").glob("*.json")):
        before = previous / "bench" / record.name
        if not before.is_file():
            continue
        lines, flagged = bench.changes(json.loads(before.read_text(encoding="utf-8")), json.loads(record.read_text(encoding="utf-8")))
        rows.append(f"{record.stem}: {flagged} counter(s) moved more than {bench.FLAG:.1%}")
        rows += [line for line in lines if "flag" in line or " new " in line or " gone " in line]
    if not rows:
        return []
    return ["", "## Benchmarks against the previous run", "", "| row | measure | before | after | change |", "| --- | --- | ---: | ---: | --- |"] + [
        row if row.startswith("|") else f"| {row} | | | | |" for row in rows
    ]


def failure_lines(log: Path, limit: int = 20) -> list[str]:
    lines = log.read_text(encoding="utf-8", errors="replace").splitlines()
    hits = [line for line in lines if FAILURE_LINE.search(line)]
    return (hits or lines)[-limit:]


def fuzz_table(out: Path) -> list[str]:
    report = out / "fuzz" / "execution.json"
    if not report.is_file():
        return []
    rows = [
        "",
        "| fuzz target | status | executions | per second | new paths | coverage | kept | crashes | hangs |",
        "| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |",
    ]
    for target, result in json.loads(report.read_text(encoding="utf-8"))["targets"].items():
        stats = result.get("afl_stats", {})
        rows.append(
            f"| {target} | {result['status']} | {stats.get('execs_done', '-')} | {stats.get('execs_per_sec', '-')} "
            f"| {stats.get('corpus_found', '-')} | {stats.get('bitmap_cvg', '-')} | {result.get('kept', '-')} "
            f"| {result.get('crashes', '-')} | {result.get('hangs', '-')} |"
        )
    return rows


def write_findings(out: Path, manifest: dict, previous_dir: Path | None) -> None:
    previous = json.loads((previous_dir / "manifest.json").read_text(encoding="utf-8")) if previous_dir else None
    before = {job["name"]: job["status"] for job in previous["jobs"]} if previous else {}
    names = [job["name"] for job in manifest["jobs"]]
    only = "" if set(names) == set(NIGHT) else f", only {', '.join(names)}"
    lines = [f"# Night {manifest['revision'][:12]}{only}: {manifest['status']}", ""]
    lines.append(f"{manifest['host']}, {manifest['started']} to {manifest['finished']}.")
    if previous:
        lines.append(f"Previous night: {previous['revision'][:12]} ({previous['status']}), {previous['finished']}.")
    lines += ["", "| job | status | minutes | previous night |", "| --- | --- | ---: | --- |"]
    for job in manifest["jobs"]:
        minutes = sum(command["seconds"] for command in job["commands"]) / 60
        lines.append(f"| {job['name']} | {job['status']} | {minutes:.0f} | {before.get(job['name'], '-')} |")
    lines += fuzz_table(out)
    lines += bench_table(out, previous_dir)
    for job in manifest["jobs"]:
        for command in job["commands"]:
            if command["exit"] != 0:
                lines += ["", f"## {job['name']}: {' '.join(command['argv'])} ({command['exit']})", "", "```"]
                lines += failure_lines(out / command["log"])
                lines += ["```"]
    (out / "findings.md").write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")


def compilers(out: Path, temporary: Path) -> list[str]:
    """The digest of each compiler B this run built, which the parts of one night must share."""
    found = [
        bootstrap_artifacts.expected(path)["B"]["sha256"]
        for path in (out / "bootstrap" / "manifest.json", temporary / "bootstrap" / "manifest.json") if path.is_file()
    ]
    staged_b = temporary / "toolchain" / "bin" / "wzi"
    if staged_b.is_file():
        found.append(bootstrap_artifacts.fingerprint(staged_b)["sha256"])
    return sorted(set(found))


def night(args: argparse.Namespace) -> int:
    jobs = {name: NIGHT[name] for name in args.job} if args.job else NIGHT
    if args.dry:
        for name, commands in jobs.items():
            if callable(commands):
                commands = commands(Path("<evidence>"), Path("<temporary>"))
            for command in commands:
                print(f"{name}: {' '.join(command)}")
        return 0
    require_unfiltered()
    if sys.platform != "linux":
        print("the night runs on Linux; on Windows run it inside WSL", file=sys.stderr)
        return 2
    if git("status", "--porcelain"):
        raise VerifyError("the working tree is not clean; evidence must bind one revision")
    revision = git("rev-parse", "HEAD")
    label = revision if set(jobs) == set(NIGHT) else f"{revision}-{'+'.join(jobs)}"
    out = args.out / label
    if (out / "manifest.json").exists() and not args.force:
        if json.loads((out / "manifest.json").read_text(encoding="utf-8")).get("status") == "pass":
            print(f"night: {label} already passed; nothing to run")
            return 0
    if out.exists():
        shutil.rmtree(out)
    (out / "logs").mkdir(parents=True)
    manifest = {
        "kind": "night",
        "revision": revision,
        "tree": git("rev-parse", "HEAD^{tree}"),
        "host": platform.platform(),
        "toolchain": {
            "rustc": version(("rustc", "-V")),
            "cargo": version(("cargo", "-V")),
            "nightly": version(("rustc", NIGHTLY, "-V")),
            "python": platform.python_version(),
        },
        "started": datetime.now(timezone.utc).isoformat(timespec="seconds"),
        "jobs": [],
        "compilers": [],
        "status": "running",
    }
    status = "pass"
    with TemporaryDirectory(prefix="wizzy-night-") as directory:
        temporary = Path(directory)
        try:
            for job, commands in jobs.items():
                if callable(commands):
                    commands = commands(out.resolve(), temporary)
                record = {"name": job, "status": "running", "commands": []}
                manifest["jobs"].append(record)
                for path in retained(job):
                    path.unlink()
                for index, argv in enumerate(commands):
                    log = out / "logs" / f"{job}-{index}.log"
                    started = time.monotonic()
                    result = run_command(argv, log, args.timeout_hours * 3600)
                    if result == 0 and runs_tests(argv) and tests_ran(log.read_text(encoding="utf-8", errors="replace")) == 0:
                        result = "ran no test"
                    record["commands"].append(
                        {
                            "argv": list(argv),
                            "exit": result,
                            "seconds": round(time.monotonic() - started, 1),
                            "log": log.relative_to(out).as_posix(),
                        }
                    )
                    if result != 0:
                        record["status"] = "fail"
                        status = "fail"
                        break
                else:
                    record["status"] = "pass"
                retain(job, out, revision)
                print(f"night: {job} {record['status']}", flush=True)
            manifest["compilers"] = compilers(out, temporary)
            if git("rev-parse", "HEAD") != revision or git("status", "--porcelain"):
                status = "unstable"
        except KeyboardInterrupt:
            status = "interrupted"
            if manifest["jobs"] and manifest["jobs"][-1]["status"] == "running":
                manifest["jobs"][-1]["status"] = status
        # Before the cleanup: a runner kills the process seconds after it interrupts it.
        manifest["status"] = status
        manifest["finished"] = datetime.now(timezone.utc).isoformat(timespec="seconds")
        write_findings(out, manifest, previous_night(args.out, label))
        write_manifest(out, manifest)
    print(f"night: {status}; findings at {out / 'findings.md'}")
    return {"pass": 0, "interrupted": 130}.get(status, 1)


def verify_passed(path: Path, part: dict, job: dict) -> dict | None:
    name = job["name"]
    if not job["commands"]:
        raise VerifyError(f"{path} records no commands for {name}")
    for index, command in enumerate(job["commands"]):
        log = f"logs/{name}-{index}.log"
        if not command.get("argv") or command.get("exit") != 0:
            raise VerifyError(f"{path} records no successful command for {log}")
        if command.get("log") != log or log not in part["files"]:
            raise VerifyError(f"{path} does not retain {log}")
    if name == "seed":
        if not {"seed/seed.json", "seed/replay.json"} <= part["files"].keys():
            raise VerifyError(f"{path} does not retain the seed inputs manifest and receipt")
        receipt = read_receipt(path.parent / "seed/replay.json")
        if receipt.get("seed_sha256") != part["files"]["seed/seed.json"]:
            raise VerifyError(f"{path} retains different seed inputs from its receipt")
    if name != "bootstrap":
        return None
    if "bootstrap/manifest.json" not in part["files"]:
        raise VerifyError(f"{path} does not retain its bootstrap manifest")
    out = path.parent / "bootstrap"
    try:
        manifest = bootstrap_artifacts.read_manifest(out / "manifest.json")
        source = manifest["source"]
        if source["revision"] != part["revision"] or source["dirty"] is not False:
            raise ValueError("bootstrap is not from the clean revision under review")
        bootstrap_artifacts.verify_products(out, manifest)
        if manifest["artifacts"]["B"]["sha256"] not in part["compilers"]:
            raise ValueError("compiler B differs from the retained bootstrap")
    except (KeyError, OSError, TypeError, ValueError) as error:
        raise VerifyError(f"{path}: {error}") from error
    return manifest


def fixed_point(args: argparse.Namespace) -> int:
    """Decide each check from the parts of one revision's night; every result a part gives a job counts."""
    if args.dry:
        for number, (holds, names) in enumerate(FIXED_POINT_CHECKS, 1):
            print(f"{number:2} {', '.join(names)}: {holds}")
        return 0
    receipt = read_receipt(args.replay) if args.replay else None
    revision = git("rev-parse", f"{args.revision}^{{commit}}")
    needed = {name for _, names in FIXED_POINT_CHECKS for name in names}
    jobs: list[dict] = []
    compilers, replays = set(), []
    bootstraps: dict[Path, dict] = {}
    for path in sorted(args.evidence.rglob("manifest.json")):
        part = json.loads(path.read_text(encoding="utf-8"))
        if part.get("kind") != "night" or part["revision"] != revision:
            continue
        ran = [job for job in part["jobs"] if job["name"] in needed]
        if not ran:
            continue
        for name, digest in part["files"].items():
            kept = path.parent / name
            if not kept.is_file() or bootstrap_artifacts.fingerprint(kept)["sha256"] != digest:
                raise VerifyError(f"{kept} is not the file the run kept")
        if any(job["status"] == "pass" and job["name"] != "sweeps" for job in ran) and not part["compilers"]:
            raise VerifyError(f"{path} records no compiler B for its passing jobs")
        # A moved checkout or an interrupted run proves nothing its jobs passed.
        proven = part["status"] in ("pass", "fail")
        for job in ran:
            if job["status"] == "pass":
                bootstrap = verify_passed(path, part, job)
                if proven and bootstrap is not None:
                    bootstraps[path.parent / "bootstrap" / "manifest.json"] = bootstrap
        compilers.update(part["compilers"])
        replays += [path.parent / name for name in part["files"] if name == "seed/replay.json"]
        jobs += [{**job, "status": job["status"] if proven else part["status"]} for job in ran]
    checks = []
    for number, (holds, names) in enumerate(FIXED_POINT_CHECKS, 1):
        ran = [job for job in jobs if job["name"] in names]
        states = {job["status"] for job in ran}
        missing = [name for name in names if name not in {job["name"] for job in ran}]
        checks.append({
            "check": number,
            "holds": holds,
            "jobs": list(names),
            "commands": [command["argv"] for job in ran for command in job["commands"]],
            "result": "fail" if "fail" in states else "not run" if missing or states != {"pass"} else "pass",
            "why": f"no run of {', '.join(missing)}" if missing else "",
        })
    last = checks[-1]
    if last["result"] == "pass":
        last["result"], last["why"] = (
            clean_replay(receipt, replays, revision, compilers, bootstraps)
            if receipt else ("not run", "needs --replay with the replay.json of a clean machine")
        )
    if len(compilers) > 1:
        for check in checks:
            check["result"], check["why"] = "fail", f"the parts tested {len(compilers)} different compilers"
    found = {check["result"] for check in checks}
    status = "pass" if found == {"pass"} else "fail" if "fail" in found else "incomplete"
    record = {"kind": "fixed-point", "revision": revision, "compilers": sorted(compilers), "status": status, "checks": checks}
    if receipt:
        record["receipt"] = receipt
    out = args.evidence / f"fixed-point-{revision}.json"
    out.write_text(json.dumps(record, indent=2, sort_keys=True) + "\n", encoding="utf-8", newline="\n")
    for check in checks:
        print(f"{check['check']:2} {check['result']}: {'; '.join(filter(None, (check['holds'], check['why'])))}")
    print(f"fixed-point: {status}; {out}")
    return 0 if status == "pass" else 1


def read_receipt(path: Path) -> dict:
    try:
        receipt = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError) as error:
        raise VerifyError(f"cannot read the replay {path}: {error}") from error
    if not isinstance(receipt, dict):
        raise VerifyError(f"{path} is not a replay receipt")
    return receipt


def valid_fingerprint(item: object) -> bool:
    if not isinstance(item, dict):
        return False
    size, digest = item.get("bytes"), item.get("sha256")
    return (
        type(size) is int and size > 0
        and isinstance(digest, str) and re.fullmatch(r"[0-9a-f]{64}", digest) is not None
    )


def clean_replay(there: dict, replays: list[Path], revision: str, compilers: set[str],
                 bootstraps: dict[Path, dict]) -> tuple[str, str]:
    """Compare a fresh machine's replay with the night and bind both to the verified bootstrap.

    The host's musl compiler builds part of the component archive, which A, B and C do not link, so a
    difference there is only reported.
    """
    if len(replays) != 1:
        return "fail", f"the night has {len(replays)} replays of its own, not one"
    if not bootstraps:
        return "fail", "the night has no passing retained bootstrap"
    component = bootstrap_artifacts.RUNTIME_ARCHIVES["wizbin-component"]
    try:
        here = json.loads(replays[0].read_text(encoding="utf-8"))
        if not there["run"]:
            return "fail", "the receipt names no workflow run"
        if there["run"] == here["run"]:
            return "fail", "the receipt is from the night's own workflow run"
        differing = [name for name in ("kind", "source", "rust", "vendor_sha256", "seed_sha256", "hops") if there[name] != here[name]]
        built, own_built = there["artifacts"], here["artifacts"]
        if here["source"]["revision"] != revision or here["source"]["dirty"] is not False:
            return "fail", "the seed did not rebuild the clean revision under review"
        bootstrap_artifacts.require_fixed_point(own_built)
        if compilers != {own_built["B"]["sha256"]}:
            return "fail", "the seed did not reproduce the compiler B the checks ran"
        if not set(bootstrap_artifacts.RUNTIME_ARCHIVES.values()) <= own_built.keys():
            return "fail", "missing runtime archive in the seed replay"
        musl = f"musl compilers {json.dumps(there['musl'], sort_keys=True)} there, {json.dumps(here['musl'], sort_keys=True)} here"
        origin = f"receipt from {there['run']}, not authenticated"
        system = there["system"]
        if differing:
            return "fail", f"the replays differ in {', '.join(differing)}; {musl}; {origin}"
        comparisons = [("the replays", built)]
        for path, bootstrap in bootstraps.items():
            if bootstrap["source"] != here["source"]:
                return "fail", f"{path} and the replays record different source"
            comparisons.append((f"the night's replay and {path}", bootstrap["artifacts"]))
        reported = []
        for label, items in comparisons:
            differences = sorted(
                name for name in items.keys() | own_built.keys()
                if name not in items or name not in own_built or items[name] != own_built[name]
            )
            if differences == [component] and all(
                valid_fingerprint(products.get(component)) for products in (items, own_built)
            ):
                reported.append(f"{component} differs between {label}")
            elif differences:
                return "fail", f"{label} differ in {', '.join(differences)}; {musl}; {origin}"
    except (KeyError, TypeError, AttributeError, ValueError) as error:
        return "fail", f"not a replay receipt: {error!r}"
    note = f"; {'; '.join(reported)}, {musl}" if reported else ""
    return "pass", f"another workflow run, on {system}, matching the retained bootstrap and replay{note}; {origin}"


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    dry = argparse.ArgumentParser(add_help=False)
    dry.add_argument("--dry", action="store_true", help="print the plan, run nothing")
    moments = parser.add_subparsers(dest="moment", required=True)
    one = moments.add_parser("changed", parents=[dry], help="the deep checks for what a change touched")
    one.add_argument("--since", default="main", help="compare with the merge base of this revision (default main)")
    one.add_argument("paths", nargs="*", help="these paths instead of the changes since --since")
    one.set_defaults(run=changed)
    one = moments.add_parser("bootstrap", parents=[dry], help="rebuild the compiler twice and compare exact bytes")
    one.add_argument("--out", type=Path, required=True, help="new directory for the toolchain, inputs, images and executables")
    one.add_argument("--against", type=Path, help="also match the exact artifacts of a prior bootstrap manifest")
    one.set_defaults(run=bootstrap)
    one = moments.add_parser("generations", parents=[dry], help="compare retained A, B, C and B on the VM")
    one.add_argument("retained", type=Path, help="output directory from a successful bootstrap")
    one.add_argument("--asan", action="store_true", help="run the corpus comparison under AddressSanitizer on Linux")
    one.add_argument("--part", help="compare only part K of N of the corpus, as K/N, and no frontend session")
    one.set_defaults(run=generations)
    one = moments.add_parser("seed", parents=[dry], help="rebuild the bootstrap offline from verified archives")
    one.add_argument("--against", type=Path, help="manifest.json of a clean bootstrap to match; without it, HEAD is rebuilt and recorded")
    one.add_argument("--out", type=Path, required=True, help="new directory for the seed manifest and the replay receipt")
    one.add_argument("--work", type=Path, help="existing directory for the gigabytes the replay builds (default beside --out)")
    one.set_defaults(run=replay_seed)
    one = moments.add_parser("gates", parents=[dry], help="run stage 0's CLI, LSP, package, native and component gates on the Wizzy compiler")
    one.add_argument("toolchain", type=Path, help="toolchain staged by scripts/toolchain.py --frontend wizzy")
    one.set_defaults(run=gates)
    moments.add_parser("land", parents=[dry], help="format, Clippy and the workspace tests").set_defaults(run=land)
    one = moments.add_parser("night", parents=[dry], help="the unattended night on Linux")
    one.add_argument("--out", type=Path, default=DEFAULT_OUT, help="evidence directory root")
    one.add_argument("--job", action="append", choices=tuple(NIGHT), help="run only this job")
    one.add_argument("--timeout-hours", type=float, default=4.0, help="deadline for each command")
    one.add_argument("--force", action="store_true", help="run even if this revision passed")
    one.set_defaults(run=night)
    one = moments.add_parser("fixed-point", parents=[dry], help="which of the eleven checks of ADR-0225 the parts of a night hold")
    one.add_argument("evidence", nargs="?", type=Path, default=DEFAULT_OUT, help="directory with the unpacked parts")
    one.add_argument("--revision", default="HEAD", help="the revision the parts checked (default HEAD)")
    one.add_argument("--replay", type=Path, help="replay.json of a clean machine, for check 11")
    one.set_defaults(run=fixed_point)
    for moment, table, about in (("ci", JOBS, "run CI jobs by name"), ("deep", DEEP, "run deep checks by name")):
        one = moments.add_parser(moment, parents=[dry], help=about)
        one.add_argument("--job", choices=tuple(table), action="append", required=True, help="repeatable")
        one.set_defaults(run=named_jobs, table=table)
    one = moments.add_parser("plan", help="the hosted jobs of the named checks, as JSON for verify.yml")
    one.add_argument("--since", default="origin/main", help="what `changed` compares with (default origin/main)")
    one.add_argument("checks", nargs="+", choices=HOSTED, metavar="CHECK", help=", ".join(HOSTED))
    one.set_defaults(run=plan)
    args = parser.parse_args(argv)
    try:
        return args.run(args)
    except VerifyError as error:
        print(error, file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
