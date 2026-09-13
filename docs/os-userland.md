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

The [scalar handoff record](research/wizards-os-scalar-handoff-2026-09-10.md) defines the
Ink-owned qualification for Wizard's OS WZ-001 through WZ-004. At one reachable pinned Ink
revision, it requires two clean source fetches using the same acquired toolchain and locked
dependencies, the standalone source-to-artifact command, version identification and
rejection, the detached runtime, the allocation-only target witness, and byte-identical
scalar artifacts. The implementation supplies those local boundaries; the exact remote
clean-fetch and two-build comparison remain pending in that record. The three
language-owned contract identities are `wizzy.bytecode-v1`, `wizzy.runtime-v1`, and
`wizzy.effects-v1`.

This handoff gives the OS owner concrete inputs for its separate compiler-gate decision
and for disposable boundary experiments. It does not open that gate, provide a Wizard's
OS adapter, establish target ABI compatibility, or deliver G-082. Durable userland work
still starts only after Foundation Gate 1 under the sequence above.

## Foundation work for the OS

| Boundary | Accepted home | Acceptance focus |
| --- | --- | --- |
| Host tooling and target runtime | M2 G-082 in [ROADMAP.md](../ROADMAP.md) | Distinct dependency budgets, one target driver for handles, ring I/O, monotonic time, console, spawn, and the bootstrap channel; preserve a `no_std` plus `alloc` runtime path |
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

The [historical OS-userland study](research/archive/os-userland-study-2026-09-04.md) preserves the
original comparison with `the-wizards-os`, its decision-log references, and the questions
that prompted the platform seam. That sibling repository owns its ABI. A Wizzy driver
must bind the actual OS revision and executable host/target evidence before claiming
compatibility; the archived constraints are not an ABI specification.

The current sequence and baseline evidence belong to the roadmap and readiness gate.
The [foundation preparation record](research/foundation-preparation-2026-09-04.md) records
this work's scope and reconciliation evidence.
