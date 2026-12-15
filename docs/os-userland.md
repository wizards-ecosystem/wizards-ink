# Wizzy and the Wizard's OS userland

Wizzy builds, runs and tests without a Bedrock checkout. Wizzy owns the
[`TargetDriver` contract](../crates/wizrt) and a [standalone implementation](../crates/wizrt-target-witness).
The OS project supplies its own adapter. A claim that a generated WebAssembly
module runs on that adapter needs a specific OS revision and a matching run
under [G-138](../ROADMAP.md). That revision belongs in the compatibility evidence.

To compile a scalar program, run `wzi build program.wzi --emit wasm --output program.wasm`.
The [module interface](../crates/wizwasm/) defines Wizzy's default symbols,
memory, console calls and exit status. The host compiler accepts alternate
symbol names through `wizwasm::Symbols`. Compiling a module and running it
against Wizzy's buffer driver require no OS source or revision.

Durable OS userland development begins after the
[Foundation and Bootstrap Baseline](launch/readiness.md#gate-1-foundation-and-bootstrap-baseline),
under [ADR-0126](decisions/0126-stability-is-earned-in-stages.md). Before that baseline,
examples, design crucibles, benchmarks, and disposable experiments supply evidence.
Reaching the baseline permits serious development; it does not require the production
compiler to be written in Wizzy immediately. Eventual public launch still requires the
fixed point and [Gate 2](launch/readiness.md#gate-2-public-preview).

## Scalar compiler handoff

Wizard's OS WZ-001 through WZ-004 require source-bound qualification of the closed
scalar v1 contract at one pinned, reachable Ink revision. No qualification has run: the
runner for it is not built.
[ADR-0114](decisions/0114-portable-bytecode-is-a-closed-runtime-contract.md) and
[ADR-0115](decisions/0115-portable-images-are-verified-and-budgeted.md) govern the
artifact; the [portable-bytecode design](design/portable-bytecode.md) owns its exact
boundary, and [STATUS.md](../STATUS.md) owns implementation status.

| External criterion | Required Ink-owned evidence |
| --- | --- |
| Wizard's OS WZ-001 | The advertised remote ref resolves to the requested full commit. Two independent empty repositories fetch it and detach at the same revision and tree. A recorded Rustup bootstrap acquires the exact committed Rust release, profile, components and bare target in a fresh evidence-local `RUSTUP_HOME`; pinned Cargo fetches all locked dependencies into a fresh evidence-local `CARGO_HOME`. |
| Wizard's OS WZ-002 | `wzi build --emit image` emits the scalar v1 artifact from standalone source. `no_std + alloc` `wizrt` decodes and loads it without `wizc`, an AST, compiler maps or host services. Detached `wizrun` supplies the host adapter and executes it without a compiler service; an unsupported major version is refused before execution. |
| Wizard's OS WZ-003 | Production-source and dependency audits and the bare `x86_64-unknown-none` builds pass. The ordinary VM, detached host adapter and allocation-only target witness execute the same shared fixture. |
| Wizard's OS WZ-004 | Builds A and B use independent clean fetches, locked inputs and separate target directories and emit byte-identical artifacts with matching SHA-256 digests. This does not claim reproducible compiler or runner binaries. |

CI's `seam` job runs the [seam check](../scripts/os_handoff_gate.py) on the working tree:
the host-tooling dependency budgets of `wizc` and `wzi` and the dependency closure below.
The bare `x86_64-unknown-none` build holds the `no_std` shape of `wizrt` and
`#![forbid(unsafe_code)]` its no-unsafe shape. The qualification runner for the pinned fetch, toolchain bootstrap
and two-clean-build comparison arrives when Wizard's OS takes the handoff.

The shared fixture is
[`compiler_vm_and_detached_runtime_agree_on_the_scalar_contract-01.wzi`](../crates/wizc/tests/fixtures/embedded/programs/artifact/compiler_vm_and_detached_runtime_agree_on_the_scalar_contract-01.wzi).
Its expected output is `portable` followed by a line feed, with SHA-256
`3f8eb8d483dcd4a2b5d317b7a61b792c2eb2188a4e8291083a6a2561419268be`.
For each build, the qualification runner copies the accepted artifact and changes only header major
version 1 to 2. `wizrun` must exit 1, write no stdout and write exactly
`error: artifact version is unsupported\n` to stderr before any platform operation.
Both rejection records must agree apart from their evidence paths.

The language-owned contract tokens are `wizzy.bytecode-v1`, `wizzy.runtime-v1` and
`wizzy.effects-v1`. The portable-bytecode design specifies their header and version rules;
these tokens are not a Wizard's OS platform ABI. The seam check requires the following
dependency closure and no build script in these crates:

| Component | Production dependencies | Development dependencies |
| --- | --- | --- |
| `wizrt` | none | none |
| `wizrun` | `wizrt` | none |
| `wizrt-target-witness` | `wizrt` | `wizc` |

The witness's integration test runs the shared fixture through the allocation-only adapter
and compares output. No compiler code enters its production closure.

A passing qualification measures one scalar artifact on one host, not package builds, other
artifacts, cross-host reproducibility or the self-hosting fixed point. Scalar v1 excludes
aggregates, resources, concurrency, capability-taking entry points and the rest of the
full language. The allocation-only witness supplies no Wizard's OS adapter or target ABI
result. Only the OS owner can use the receipt in its separate compiler-gate decision;
this procedure does not open that gate, deliver G-082 or open Foundation Gate 1. Durable
userland work still starts only after the baseline above.

## Foundation work for the OS

| Boundary | Accepted home | Acceptance focus |
| --- | --- | --- |
| Host tooling and target runtime | M2 G-082 in [ROADMAP.md](../ROADMAP.md) | `scripts/os_handoff_gate.py` checks the dependency budgets for the host tools and shipped runtime. `wizrt::TargetDriver` covers handles, ring I/O, monotonic time, console, spawn and the bootstrap channel on the `no_std` plus `alloc` path. [ADR-0199](decisions/0199-two-drivers-two-budgets-one-deferred-output.md) assigns the core Wasm output and OS run to G-138. |
| Systems data | M1 G-048 to G-050, [ADR-0134](decisions/0134-systems-numerics-and-bytes-are-ordinary-types.md) | Sized and unsigned integers, `Byte`, value-semantic `Bytes`, explicit numeric conversions and overflow modes |
| Authority | M2 G-070 to G-072, [authority design](design/authority.md) | Capabilities attenuate at operations; the target driver must not invent ambient environment or filesystem-root APIs |
| Foreign boundaries | M2 G-077 to G-079, [ADR-0128](decisions/0128-there-are-two-foreign-boundaries.md) | Isolated Wasm components and generated, contract-checked native C-ABI bindings are separate boundaries |
| Resource movement | M1 G-051 and G-052, [ADR-0132](decisions/0132-a-resource-may-move-between-tasks-atomically.md) | Eligible resources move atomically; ordinary data keeps value semantics; cleanup and cancellation preserve ownership |
| Fault isolation | G-090 and G-091, [ADR-0130](decisions/0130-a-bug-kills-a-fault-domain-and-a-supervisor-reports-it.md) | A supervisor observes failure from outside the domain; a panic does not resume ordinary code |
| Larger userland workloads | M6 and M7, [ADR-0131](decisions/0131-identity-lives-in-an-owned-graph-domain.md) and [ADR-0135](decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md) | Graph domains, multicore, actors, and expert shared memory mature after the preview unless an accepted blocker pulls them earlier |

These rows are navigation to existing requirements, not an additional backlog or a claim
that those requirements hold. G-082 belongs to M2; the complete OS runtime and application
suite draw on the later platform. The
[portable-bytecode contract](design/portable-bytecode.md) specifies the detached scalar
runtime's exact boundary and must not be read as full-language OS support.

## Cross-repository evidence

The [historical OS-userland study](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/archive/os-userland-study-2026-09-04.md) preserves the
original comparison with `the-wizards-os`, its decision-log references, and the questions
that prompted the platform seam. That sibling repository owns its ABI. A Wizzy driver
must bind the actual OS revision and executable host/target evidence before claiming
compatibility; the archived constraints are not an ABI specification.

The current sequence and baseline evidence belong to the roadmap and readiness gate.
The [foundation preparation record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/foundation-preparation-2026-09-04.md) records
this work's scope and reconciliation evidence.
