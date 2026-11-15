# Wizzy and the Wizard's OS userland

The Wizard's OS is a first-class proving ground for Wizzy's userland model. The kernel
remains outside Wizzy's scope. The [roadmap](../ROADMAP.md#program-map) owns the work and
[STATUS.md](../STATUS.md) owns what the implementation can do.

Durable OS userland development begins after the
[Foundation and Bootstrap Baseline](launch/readiness.md#gate-1-foundation-and-bootstrap-baseline),
under [ADR-0126](decisions/0126-stability-is-earned-in-stages.md). Before that baseline,
examples, design crucibles, benchmarks, and disposable experiments supply evidence.
Reaching the baseline permits serious development; it does not require the production
compiler to be written in Wizzy immediately. Eventual public launch still requires the
fixed point and [Gate 2](launch/readiness.md#gate-2-public-preview).

## Scalar compiler handoff

Wizard's OS WZ-001 through WZ-004 require source-bound qualification of the closed
scalar v1 contract at one pinned, reachable Ink revision. This procedure is prepared;
the remote two-clean-build comparison has no passing result recorded here.
[ADR-0114](decisions/0114-portable-bytecode-is-a-closed-runtime-contract.md) and
[ADR-0115](decisions/0115-portable-images-are-verified-and-budgeted.md) govern the
artifact; the [portable-bytecode design](design/portable-bytecode.md) owns its exact
boundary, and [STATUS.md](../STATUS.md) owns implementation status.

| External criterion | Required Ink-owned evidence |
| --- | --- |
| Wizard's OS WZ-001 | The advertised remote ref resolves to the requested full commit. Two independent empty repositories fetch it and detach at the same revision and tree. A recorded Rustup bootstrap acquires the exact committed Rust release, profile, components and bare target in a fresh evidence-local `RUSTUP_HOME`; pinned Cargo fetches all locked dependencies into a fresh evidence-local `CARGO_HOME`. |
| Wizard's OS WZ-002 | `wzi build` emits the scalar v1 artifact from standalone source. `no_std + alloc` `wizrt` decodes and loads it without `wizc`, an AST, compiler maps or host services. Detached `wizrun` supplies the host adapter and executes it without a compiler service; an unsupported major version is refused before execution. |
| Wizard's OS WZ-003 | Production-source and dependency audits and the bare `x86_64-unknown-none` builds pass. The ordinary VM, detached host adapter and allocation-only target witness execute the same shared fixture. |
| Wizard's OS WZ-004 | Builds A and B use independent clean fetches, locked inputs and separate target directories and emit byte-identical artifacts with matching SHA-256 digests. This does not claim reproducible compiler or runner binaries. |

Run the qualification manually from the repository root after the selected implementation
commit is reachable at the advertised remote. Replace `<reachable-commit>` with that full
commit; the command below is a procedure, not a recorded run:

```text
python3 scripts/os_handoff_gate.py --revision <reachable-commit> --remote https://github.com/wizards-ecosystem/wizards-ink.git --ref refs/heads/main --output target/os-handoff-final
```

The [gate runner](../scripts/os_handoff_gate.py) owns the executable checks. The merge tier runs
its static half, `--seam-only`, which checks the two dependency budgets and the runtime's shape on
the working tree; nothing schedules the manual, revision-specific qualification above. The runner validates
only the supported `rust-toolchain.toml` fields (`channel`, `profile`, `components`,
`targets`), requires an exact release, a profile and the bare target, and rejects unknown
fields, duplicate names and multi-token names. It acquires that complete configuration,
runs pinned `cargo fetch --locked` once, then builds offline with the shared fetched
package cache and separate build targets. It removes ambient build flags, disables
incremental compilation and records the controlled environment, including the pinned
commit timestamp as `SOURCE_DATE_EPOCH`.

Each checkout must stay clean before and after its host build, target-witness test,
bare-target build and artifact execution. The schema-1 `execution.json` report retains
the remote/ref and advertised object, source revision/tree and input hashes, host and tool
identities, exact commands and environments, working directories, exit status, durations,
bounded stdout/stderr hashes, per-build executable hashes and artifact comparisons. A
passing receipt also names that report's SHA-256; missing, failed or unexecuted fields are
not evidence.

The shared fixture is
[`compiler_vm_and_detached_runtime_agree_on_the_scalar_contract-01.wzi`](../crates/wizc/tests/fixtures/embedded/programs/artifact/compiler_vm_and_detached_runtime_agree_on_the_scalar_contract-01.wzi).
Its expected output is `portable` followed by a line feed, with SHA-256
`3f8eb8d483dcd4a2b5d317b7a61b792c2eb2188a4e8291083a6a2561419268be`.
For each build, the runner copies the accepted artifact and changes only header major
version 1 to 2. `wizrun` must exit 1, write no stdout and write exactly
`error: artifact version is unsupported\n` to stderr before any platform operation.
Both rejection records must agree apart from their evidence paths.

The language-owned contract tokens are `wizzy.bytecode-v1`, `wizzy.runtime-v1` and
`wizzy.effects-v1`. The portable-bytecode design specifies their header and version rules;
these tokens are not a Wizard's OS platform ABI. The source and resolved-metadata audits
require the following dependency closure, rejecting build scripts or production
dependencies in `wizrt`, misdirected aliases and host/compiler references in its
production sources:

| Component | Production dependencies | Development dependencies |
| --- | --- | --- |
| `wizrt` | none | none |
| `wizrun` | `wizrt` | none |
| `wizrt-target-witness` | `wizrt` | `wizc` |

The witness's exact-filter integration test must report one pass. Its audited body checks
the shared source, runs the ordinary VM, builds the artifact, executes it through the
allocation-only adapter and compares output; comments and string literals do not satisfy
that audit. No compiler code enters its production closure.

A passing run measures one scalar artifact on one host, not package builds, other
artifacts, cross-host reproducibility or the self-hosting fixed point. Scalar v1 excludes
aggregates, resources, concurrency, capability-taking entry points and the rest of the
full language. The allocation-only witness supplies no Wizard's OS adapter or target ABI
result. Only the OS owner can use the receipt in its separate compiler-gate decision;
this procedure does not open that gate, deliver G-082 or open Foundation Gate 1. Durable
userland work still starts only after the baseline above.

## Foundation work for the OS

| Boundary | Accepted home | Acceptance focus |
| --- | --- | --- |
| Host tooling and target runtime | M2 G-082 in [ROADMAP.md](../ROADMAP.md) | Two drivers, two budgets ([ADR-0199](decisions/0199-two-drivers-two-budgets-one-deferred-output.md)): `scripts/os_handoff_gate.py` enforces the host-tooling and shipped-runtime dependency budgets, and `wizrt::TargetDriver` names handles, ring I/O, monotonic time, console, spawn, and the bootstrap channel; the `no_std` plus `alloc` runtime path stays. The core Wasm module and its run on an OS driver wait for a bound Bedrock revision and G-109 |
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
