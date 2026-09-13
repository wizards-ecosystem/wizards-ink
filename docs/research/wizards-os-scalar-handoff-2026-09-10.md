# Wizard's OS scalar compiler handoff plan

This qualification plan will bind Wizard's OS WZ-001 through WZ-004 to one reachable
Ink revision and one closed scalar v1 artifact when its source-bound gate passes. Every
exact result remains pending until then; this record does not declare the Wizard's OS
compiler gate open.

Every `PENDING_*` value below is an unexecuted template field. None is evidence.

This is evidence, not law. [ADR-0114](../decisions/0114-portable-bytecode-is-a-closed-runtime-contract.md)
and [ADR-0115](../decisions/0115-portable-images-are-verified-and-budgeted.md) govern the
artifact. [The portable-bytecode design](../design/portable-bytecode.md) owns its current
boundary, and [STATUS.md](../../STATUS.md) owns current implementation status.

## Result

| Field | Recorded result |
| --- | --- |
| Gate status | `PENDING_HANDOFF_STATUS` |
| Evidence class | `tested`, after the gate status is `pass` |
| Reachable revision | `PENDING_REACHABLE_REVISION` |
| Remote and ref | `https://github.com/wizards-ecosystem/wizards-ink.git`, `refs/heads/main` |
| Advertised remote object | `PENDING_REMOTE_OBJECT` |
| Git tree | `PENDING_GIT_TREE` |
| Report | `target/os-handoff-final/execution.json` |
| Report SHA-256 | `PENDING_HANDOFF_REPORT_SHA256` |
| Report schema | `1` |

The gate resolves the named remote ref to the requested revision before either checkout.
It creates two independent empty repositories, fetches the ref into each, detaches both at
that revision, and requires their trees and source identities to match. It checks that each
checkout stays clean after the host build, target-witness test, bare-target build and
artifact execution.

## Wizard's OS criteria

| External criterion | Ink-owned evidence at the pinned revision |
| --- | --- |
| Wizard's OS WZ-001 | The remote advertises `PENDING_REACHABLE_REVISION`; both empty checkouts fetch it. A recorded Rustup bootstrap acquires the committed Rust release, profile, components and bare target in a fresh evidence-local `RUSTUP_HOME`. Pinned Cargo then fetches every locked dependency into a fresh evidence-local `CARGO_HOME`. |
| Wizard's OS WZ-002 | `wzi build` emits a v1 `WIZART` artifact from standalone source. Under `no_std + alloc`, `wizrt` decodes and loads it without `wizc`, an AST, compiler maps or host services. Detached `wizrun` supplies the host adapter, executes the artifact without a compiler service, and rejects major version 2 before execution. |
| Wizard's OS WZ-003 | `wizrt` and the target witness declare `#![no_std]` and use `alloc`. The gate requires the production dependency audit and bare-target build to pass and the host and allocation-only adapters to execute the same fixture. |
| Wizard's OS WZ-004 | Builds A and B start from independent clean fetches with locked inputs and emit byte-identical artifacts with SHA-256 `PENDING_ARTIFACT_SHA256`. |

Only the Wizard's OS owner may use this evidence in a separate gate-opening ADR. Passing
these four Ink-owned criteria does not itself change that repository's gate.

## Pinned inputs

| Input | Identity |
| --- | --- |
| Rust release from `rust-toolchain.toml` | `1.97.1` |
| `rust-toolchain.toml` SHA-256 | `PENDING_RUST_TOOLCHAIN_SHA256` |
| `Cargo.lock` SHA-256 | `PENDING_CARGO_LOCK_SHA256` |
| Git commit timestamp / `SOURCE_DATE_EPOCH` | `PENDING_SOURCE_DATE_EPOCH` |
| Shared scalar fixture | `crates/wizc/tests/fixtures/embedded/programs/artifact/compiler_vm_and_detached_runtime_agree_on_the_scalar_contract-01.wzi` |
| Shared fixture SHA-256 | `PENDING_FIXTURE_SHA256` |
| Host system and machine | `PENDING_HOST_PLATFORM` |
| Python version | `PENDING_PYTHON_VERSION` |
| Git version | `PENDING_GIT_VERSION` |
| Rustup bootstrap version | `PENDING_RUSTUP_VERSION` |
| Cargo version | `PENDING_CARGO_VERSION` |
| rustc version | `PENDING_RUSTC_VERSION` |

Toolchain acquisition uses a newly created evidence-local `RUSTUP_HOME` and the exact
release, profile, components and targets committed in `rust-toolchain.toml`. Every Cargo
and rustc command then runs through `rustup run 1.97.1`. Dependency acquisition uses a
newly created evidence-local `CARGO_HOME` and one pinned `cargo fetch --locked`. Both builds
then run with `CARGO_NET_OFFLINE=true`, the shared fetched dependency cache and separate
target directories.

The runner accepts only one top-level `[toolchain]` table. It requires one exact released
channel and one rustup profile, accepts only the `channel`, `profile`, `components`, and
`targets` fields, rejects duplicate or multi-token component and target names, and requires
the `x86_64-unknown-none` target. The complete validated configuration is part of the source
identity compared across both clean fetches.

## Contract identities

| Contract | Version 1 token |
| --- | --- |
| Artifact | `wizzy.bytecode-v1` |
| Runtime | `wizzy.runtime-v1` |
| Platform-import encoding | `wizzy.effects-v1` |

The artifact header identifies magic `WIZART\0\0`, major version 1 and minor version 0.
These are language-owned contract identities. They do not name a Wizard's OS platform
ABI.

## Gate command and environment

From the repository root on a host that can reach the recorded remote, run:

```text
python3 scripts/os_handoff_gate.py --revision PENDING_REACHABLE_REVISION --remote https://github.com/wizards-ecosystem/wizards-ink.git --ref refs/heads/main --output target/os-handoff-final
PENDING_HANDOFF_COMMAND_OUTPUT
```

The repository owner runs this gate manually after the implementation commit is reachable
at the advertised remote. CI tests the runner itself but does not schedule the two-clean-
fetch qualification, because its result must be attached to the exact revision selected
for handoff.

The runner removes ambient build flags and sets the following values for checkout, tool,
and build commands. Absolute evidence paths and the allowed host path variables are copied
into the report; their final exact mappings are retained here as JSON.

| Scope | Exact environment |
| --- | --- |
| Checkout, toolchain and dependency acquisition, build A and build B | `PENDING_HANDOFF_ENVIRONMENTS` |

Every controlled environment sets `CARGO_INCREMENTAL=0`, `CARGO_TERM_COLOR=never`,
`GIT_TERMINAL_PROMPT=0`, `LANG=C`, `LC_ALL=C`, `NO_COLOR=1`, `RUST_BACKTRACE=0`, and
`TZ=UTC`. Toolchain, fetch and build environments set `RUSTUP_HOME` to the fresh
evidence-local Rustup directory, `CARGO_HOME` to the fresh evidence-local Cargo directory,
and `SOURCE_DATE_EPOCH` to the pinned commit timestamp. Each build additionally sets its
own `CARGO_TARGET_DIR` and `CARGO_NET_OFFLINE=true`.

## Clean builds and artifact execution

Before either build, the gate acquires the pinned toolchain and fetches the locked
dependencies once:

```text
rustup toolchain install 1.97.1 --profile minimal --component rustfmt,clippy --target x86_64-unknown-none --no-self-update
rustup run 1.97.1 cargo fetch --locked
```

Each clean checkout then runs these operations in order. The report records commands,
working directories, exit status, duration and bounded stdout and stderr hashes:

```text
rustup run 1.97.1 cargo metadata --format-version 1 --locked --offline
rustup run 1.97.1 cargo build --release --locked -p wzi -p wizrun
rustup run 1.97.1 cargo test -p wizrt-target-witness --test fixture --locked -- --exact allocation_only_adapter_runs_the_compiler_fixture
rustup run 1.97.1 cargo build --release --locked -p wizrt -p wizrt-target-witness --target x86_64-unknown-none
<checkout target>/release/wzi build <checkout fixture> --output <evidence build>/scalar-contract.wzb
<checkout target>/release/wizrun <evidence build>/scalar-contract.wzb
```

| Build | Source revision/tree, artifact bytes/version/SHA-256, detached stdout/SHA-256 |
| --- | --- |
| A | `PENDING_HANDOFF_BUILD_A_RESULT` |
| B | `PENDING_HANDOFF_BUILD_B_RESULT` |

The complete comparison is `PENDING_HANDOFF_COMPARISON_RESULT`. The expected fixture
output is `portable` followed by a line feed, with SHA-256
`3f8eb8d483dcd4a2b5d317b7a61b792c2eb2188a4e8291083a6a2561419268be`.

The compiler and detached-runner executable identities remain per build because this gate
does not claim reproducible compiler binaries:

| Build | `wzi` and `wizrun` SHA-256 |
| --- | --- |
| A | `PENDING_HANDOFF_EXECUTABLES_A` |
| B | `PENDING_HANDOFF_EXECUTABLES_B` |

## Version refusal

For each build, the gate copies the accepted artifact and changes only its header major
version from 1 to 2. Detached `wizrun` must exit 1, write nothing to stdout, and write
exactly `error: artifact version is unsupported\n` to stderr before any platform operation.

| Build | Rejected version, exit, mutated artifact SHA-256, stderr SHA-256 and exact outcome |
| --- | --- |
| A | `PENDING_HANDOFF_REJECTION_A` |
| B | `PENDING_HANDOFF_REJECTION_B` |

The two rejection records must agree apart from their evidence paths. Their comparison is
`PENDING_UNSUPPORTED_VERSION_REJECTED`.

## Runtime seam and dependency audit

The source audit and Cargo's resolved metadata reject a build script or production
dependency in `wizrt`, any dependency alias that resolves to another package or path, and any
`std`, compiler, CLI or host-runner reference in its production sources. It requires the
three public ABI constants to equal the tokens recorded above and enforces this closure:

| Component | Production dependencies | Development dependencies | Compiler in production closure |
| --- | --- | --- | --- |
| `wizrt` | none | none | no |
| `wizrun` | `wizrt` | none | no |
| `wizrt-target-witness` | `wizrt` | `wizc` | no |

`wizc` is present only as the target witness's resolved development dependency. The gate
runs the one named integration test with an exact filter and requires libtest to report
exactly one pass. Its source audit requires the named test body to analyze and check the
shared fixture, run the ordinary VM, build the artifact, run it through the allocation-only
adapter, and compare their output. Comments and string literals cannot satisfy that audit.
No compiler code enters the target witness's production closure.

| Seam evidence | Result |
| --- | --- |
| `wizrt` `no_std + alloc`, production source and manifest hashes | `PENDING_HANDOFF_WIZRT_SEAM` |
| `wizrun` manifest and production dependency audit | `PENDING_HANDOFF_WIZRUN_SEAM` |
| Target-witness source, manifest, test hashes and fixture comparison | `PENDING_HANDOFF_TARGET_WITNESS` |
| Bare `x86_64-unknown-none` release builds A and B | `PENDING_HANDOFF_BARE_TARGET_BUILDS` |

## Evidence boundary

When completed, this record will measure one scalar artifact on one host from one pinned
revision. It will not establish byte-identical compiler binaries, package builds, other
artifacts, cross-host reproducibility, or the self-hosting fixed point. The scalar contract
excludes aggregates, resources, concurrency, capability-taking entry points and the rest
of the full language.

The allocation-only witness proves that the current runtime seam can be built without host
services and can execute the shared scalar fixture. It is not a Wizard's OS adapter, does
not define or validate the OS target ABI, does not implement G-082, and does not open
Foundation Gate 1. Durable Wizard's OS userland work remains gated by the sequence in
[Wizzy and the Wizard's OS userland](../os-userland.md).
