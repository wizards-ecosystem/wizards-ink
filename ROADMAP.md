# Wizzy Roadmap

Sequencing rule: **design from programs inward.** Each milestone ships the spec and
examples first, implementation second, and no later milestone is declared held until its
gate is met. Nothing on this roadmap silently overrides an accepted decision: records live
in [docs/decisions/](docs/decisions/), revisiting one requires new evidence and a
superseding or amending record.
[STATUS.md](STATUS.md) states what is true of the tree today; this file owns future work.

Start with the [program map](#program-map), then the
[Foundation work](#v03-foundation-m0-to-m3) and its acceptance rows. The
[decision points](#decision-points) identify deferred choices.

## Program map

The program is dependency-ordered. Later work may prototype early, but no milestone is
declared held out of order. Versions name gates, not maturity: `v0.3` is the version whose
exit is the Foundation and Bootstrap Baseline, not a promise about what a `v0.3` compiler
is fit for. The program began as one planning document, the
[godfile of 2026-09-03](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/archive/godfile-2026-09-03.md).
It numbered its work items in a ledger from G-001 and its owner decisions D01 to D18;
D17 is the six ergonomic forms of
[ADR-0136](docs/decisions/0136-six-ergonomic-changes-close-the-syntax-faucet.md). Every one
of its ledger items has exactly one row in the milestone tables below. [GOVERNANCE.md](GOVERNANCE.md) says how a row is added, moved, or
removed.

| Milestone | Version | Scope | Gate |
| --- | --- | --- | --- |
| M0 | v0.3 | Law reconciliation: [ADR-0125](docs/decisions/0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md) to [ADR-0136](docs/decisions/0136-six-ergonomic-changes-close-the-syntax-faucet.md), this map, and the milestone tables | The M0 slice green: records, index, staged thesis and status, and the program tests; held at `57a1d77` ([declaration](docs/declarations/m0.md)) |
| M1 | v0.3 | G-020 and G-021 open the compiler repairs; after G-020 through G-028 hold, explicit interfaces lead the corpus-driven batch of D17's six forms, systems numerics and `Bytes`, stored-function effect rows, and `Transfer` | The M1 delivery stages qualify current execution paths; all non-standing M1 rows hold, and later boundary stages remain explicit; held at `80cf76c` ([declaration](docs/declarations/m1.md)) |
| M2 | v0.3 | Attenuation, host modes, packages, sandboxed build plugins, the native C ABI, Wasm components, and the minimal supervised fault boundary | The G-072 threat model at entry; at exit, a sandboxed third-party package installed, capability-audited, and run with attenuated authority end to end |
| M3 | v0.3 exit | The Foundation and Bootstrap Baseline: a declared internal language level and its immutable gate record | [Gate 1](docs/launch/readiness.md#gate-1-foundation-and-bootstrap-baseline) |
| M4 | v0.4 | Value layout and ahead-of-time native, the self-hosted compiler, and the A builds B builds C fixed point | B and C byte-identical after normalized metadata, reproducible from a clean machine |
| M5 | v0.5 | The first public preview; repository visibility and the first promoted release happen together | [Gate 2](docs/launch/readiness.md#gate-2-public-preview) |
| M6 | after the preview | Multicore, supervision maturity, actors, expert shared memory, graph domains, and package-manager distribution | Each M6 row's acceptance under multicore simulation and replay, or its stated clean-machine distribution check |
| M7 | 1.0 | The Wizard's OS userland and the 1.0 evidence | [Gate 3](docs/launch/readiness.md#gate-3-10-stability) |

Rows in the milestone tables read: **Status** as `held` or `open`, **Decision** in one
line, **Depends on** as the ledger ids that must hold before the row starts and, marked
`(hold)`, those that must also hold before it is declared held, **Record** as the accepted
decision that carries the item or `none yet` where the item is engineering under existing
law, and **Acceptance** as the condensed test. The G-020 and G-021 records are written in
their own slices.

A row is `held` when the owner, or the release delegate
[ADR-0167](docs/decisions/0167-the-integrator-declares-m1-rows-as-release-delegate.md) names for M1 and
[ADR-0200](docs/decisions/0200-the-integrator-declares-m2-on-what-a-tier-runs.md) names for M2, has declared its acceptance met, and its Acceptance links
the declaration page, whose record binds the revision and the limitations; every other row is `open`.
There is no third value. Blocked is not a status but a reading of two columns: a row is
ready when it is `open` and every unmarked dependency is `held`, and blocked when it is
`open` and one is not. A row may be declared `held` only when every dependency, marked or
not, is `held`
([ADR-0149](docs/decisions/0149-a-row-starts-on-its-design-and-holds-on-its-evidence.md)).
Sub-row granularity belongs to a
delivery-stage table, not to a status. So what can start now is computed, not narrated,
and [docs/lanes.md](docs/lanes.md) assigns those rows to lanes owning disjoint paths.

## v0.3: Foundation (M0 to M3)

v0.3 is the version whose exit is the Foundation and Bootstrap Baseline. It is four
milestones, dependency-ordered: the law is reconciled (M0), the compiler is repaired and
the final pre-baseline surface lands (M1), the authority, package, and interop vertical
slice is built (M2), and the baseline is declared (M3). What is not in a table below is in
[Roadmap subtraction](#roadmap-subtraction).

### M0: Law reconciliation

M0 reconciled the law: the twelve records
[ADR-0125](docs/decisions/0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md)
to [ADR-0136](docs/decisions/0136-six-ergonomic-changes-close-the-syntax-faucet.md) carry
the planning document's owner decisions, D01 to D18, into law. The owner declared it held
([declaration](docs/declarations/m0.md)).

| ID | Status | Decision | Depends on | Record | Acceptance |
| --- | --- | --- | --- | --- | --- |
| G-001 | held | Frontier-first, human-first, evidence-bound is the governing stance; technical leverage leads and readability is a delivery constraint | none | [ADR-0125](docs/decisions/0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md) | Held at `57a1d77` ([declaration](docs/declarations/m0.md)) |
| G-002 | held | An identity register classifies every major choice as identity, baseline contract, current implementation, experiment, or deferred, with the evidence needed to reopen it | G-001 | [ADR-0125](docs/decisions/0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md) | Held at `57a1d77` ([declaration](docs/declarations/m0.md)) |
| G-003 | held | Feature subtraction is a gate: every proposal is scored on the nine rubric rows and a feature with no accepted program cannot enter an active milestone | G-001 | [ADR-0125](docs/decisions/0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md) | Held at `57a1d77` ([declaration](docs/declarations/m0.md)) |
| G-004 | held | One launch gate becomes three: Foundation, public preview, and 1.0 stability | none | [ADR-0126](docs/decisions/0126-stability-is-earned-in-stages.md) | Held at `57a1d77` ([declaration](docs/declarations/m0.md)) |
| G-005 | held | Every safety, performance, or security sentence carries one of the closed evidence classes, and the check is mechanical | none | [ADR-0125](docs/decisions/0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md) | Held at `57a1d77` ([declaration](docs/declarations/m0.md)) |
| G-006 | held | The root `Caps` fact is stated exactly: a permitted launch hands `fn main(caps: Caps)` an unforgeable root, nothing narrows it below the entry, and no standard-library operation takes one | none | [ADR-0123](docs/decisions/0123-a-root-grant-is-what-was-checked-and-permitted.md) | Held at `57a1d77` ([declaration](docs/declarations/m0.md)) |
| G-007 | held | Owner-led governance before 1.0: the owner is the final design authority, public reaction is evidence rather than a vote, and delegation follows demonstrated judgment | none | [ADR-0125](docs/decisions/0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md) | Held at `57a1d77` ([declaration](docs/declarations/m0.md)) |
| G-008 | held | [STATUS.md](STATUS.md) is the sole current-state source, this file owns future work, and README and the site stage both | none | none yet | Held at `57a1d77` ([declaration](docs/declarations/m0.md)) |

### M1: Foundation repair and the final pre-baseline surface

M1 repaired the compiler and landed the final pre-baseline surface.
[ADR-0133's migration sequence](docs/decisions/0133-an-interface-is-conformed-to-explicitly.md#migration-status)
requires G-020 through G-028 to hold before explicit interfaces (G-046). G-020, G-021, G-022 and
G-027 were held on 2026-09-06 and G-025 on 2026-09-22; G-023, G-024, G-026, G-028 and G-046 were
declared together on 2026-10-29. Read as (the release delegate's reading): the order held in the
checking, since each of those four was checked against its own clauses at `80cf76c` before G-046.
The batch rows and G-031 started on the implemented interface and query contracts
([ADR-0162](docs/decisions/0162-the-surface-batch-starts-on-the-implemented-interface-contract.md)).

After interfaces, the accepted surface comprises D17's six forms
([ADR-0136](docs/decisions/0136-six-ergonomic-changes-close-the-syntax-faucet.md)),
systems numerics and `Bytes` ([ADR-0134](docs/decisions/0134-systems-numerics-and-bytes-are-ordinary-types.md)),
stored-function effect rows, and `Transfer`
([ADR-0132](docs/decisions/0132-a-resource-may-move-between-tasks-atomically.md)). Their rows
carry the remaining dependencies. D17's six forms landed together in M1. Under G-055, which
ADR-0136 calls closing the syntax faucet, no further syntax enters before the baseline without
a superseding owner decision and an accepted program;
[ADR-0164](docs/decisions/0164-a-query-reads-its-receiver.md) records
`read` as such an exception. No additional surface is admitted by this sequencing.

**Compiler query API (the queries below ship; partial-program execution is deferred)**
([spec/04](docs/spec/04-expressions-and-control-flow.md),
[design/compiler-architecture.md](docs/design/compiler-architecture.md)): typed holes
(`???`) check as the type that belongs there, warn rather than error, never cascade,
exempt their function's `uses` clause from checking, and trap identically on both
backends when reached; `holes` and `fits` rank what would fill one (what already has
the type, then what would after a call) and drop any candidate whose effects the
enclosing clause does not allow. `expectedType`, `allowedEffects` and `contextFor` each take
a file, line and column and answer on the recovered expression paths the query API supports,
whether or not a hole is written there; all three have shipped
([ADR-0029](docs/decisions/0029-marked-core.md)). A bare missing right-hand side recovers as
`Unit` and offers no `fits`, not every incomplete parser state is a hole position, and
`contextFor` returns nothing at a position with no expression to fill
([compiler architecture](docs/design/compiler-architecture.md)). Partial-program execution
(running *around* a hole rather than trapping at it, the marked calculus taken all the
way to execution) is deferred from active scope under
[Roadmap subtraction](#roadmap-subtraction); M1 ships the queries and the M1 checker
repairs keep the hole machinery inside the G-021 transaction. The other half of
[ADR-0023](docs/decisions/0023-theory-first.md) decision 5, a prefix-typability query,
was built in M1 as G-031 (decided 2026-09-06).

**Effect rows in function types** (`fn() -> T uses fs.read`), so an effectful function
value can be stored or returned, which is the boundary of rank-1 inference. Rows are ordered by
set inclusion, and that is the only subtyping in the language
([ADR-0037](docs/decisions/0037-surface-forks.md) §4). By-value and `read` parameter
callbacks stay implicitly capture-polymorphic; a bare `fn(A) -> B` that is stored, or that
types an `inout` parameter
([ADR-0169](docs/decisions/0169-an-inout-function-parameter-has-a-fixed-row.md)), stays
authority-free unless a row is written or inferred, and tools label that position-dependent
rule where the function type is shown (G-047). `Json` as an additional derived trait
([ADR-0027](docs/decisions/0027-serialization.md)) landed in M1 after interfaces qualified.
G-046's serializer and decoder crucible, one of its eight demanding test programs, uses explicit ordinary interface codecs to
qualify dispatch; it does not require derived JSON. M1-S3 extends that program with
derived codecs and ordinary `std.json`, including wide numerics and bytes from M1-S2.

**Gate:** the [M1 delivery stages](#m1-delivery-stages) qualify the tree walker, VM and
native tier where named, with applicable retained fuzz and resource-budget evidence and
the syntax faucet closed. Every row below holds except the standing G-029, G-092,
G-110 and G-120 obligations, whose M1 stages must qualify and whose later stages remain
open. [ADR-0155](docs/decisions/0155-milestone-evidence-follows-delivery-stages.md)
records this boundary; it removes no acceptance clause and declares no row held.

**Held at `80cf76c`.** The release delegate
[ADR-0167](docs/decisions/0167-the-integrator-declares-m1-rows-as-release-delegate.md) names
declared M1 held, and the record the [declaration page](docs/declarations/m1.md) links binds that
revision and states the limitations. Every non-standing M1 row is `held`; G-029, G-092, G-110 and G-120 stay `open`
with their M1 stages qualified, and their later stages are the
[later-stages table's](#later-stages-of-m1-obligations). The owner may reopen any delegated
declaration.

The [WZAUDIT suite](evals/leetcode/README.md) is the ongoing algorithm and tooling evaluation
for G-056 and G-110. A current pass requires a new source-bound result and cannot be inferred
from an author's status.

| ID | Status | Decision | Depends on | Record | Acceptance |
| --- | --- | --- | --- | --- | --- |
| G-020 | held | Public `wizc` APIs run on the caller's ordinary thread stack; `on_big_stack` and its duplicates go | G-001, G-002, G-003, G-004, G-005, G-006, G-007, G-008 | none yet | Held at `57a1d77` ([declaration](docs/declarations/m0.md)) |
| G-021 | held | One inference transaction owns every speculative checker mutation; transactions nest and nothing mutates outside them | G-001, G-002, G-003, G-004, G-005, G-006, G-007, G-008 | none yet | Held at `57a1d77` ([declaration](docs/declarations/m0.md)) |
| G-022 | held | Checker modules are split by state ownership after G-021: probing, patterns, exclusivity, marks, hole fits, and existing trait obligations; G-046 adds user-declared interface obligations | G-021 | none yet | Held at `57a1d77` ([declaration](docs/declarations/m0.md)) |
| G-023 | held | Independent semantic oracles stand beside the backend differential: metamorphic tests, a small-step Core reference, per-pass WIR invariants, translation validation for native regions | G-021 | [implemented and tested continuation ownership correction](docs/decisions/0152-inserted-instructions-use-continuation-ownership.md) | Held at `80cf76c` ([declaration](docs/declarations/m1.md)) |
| G-024 | held | Compiler resource exhaustion is a designed failure: hostile source yields bounded diagnostics, never an abort, hang, or allocation explosion, and long-lived compiler and editor state stays bounded across repeated operations, discarded candidates and cancellation | G-020 | [ADR-0143](docs/decisions/0143-the-compiler-owns-its-incremental-state.md), [ADR-0177](docs/decisions/0177-three-kinds-of-compiler-limit.md) | Held at `80cf76c` ([declaration](docs/declarations/m1.md)) |
| G-025 | held | Fuzzing is a permanent matrix over lexer, parser, formatter, lowering, checker, rollback, linearity, effects, packages, bytecode, backends, capability scopes, bindings, and migrations | G-020, G-021 | none yet | Held at `d44141f` ([declaration](docs/declarations/m1.md)) |
| G-026 | held | The unsafe runtime TCB is a security-critical subsystem: optimized RC stays, and allocator, reuse, and deferred-drop code carry expanded Miri, sanitizers, fault injection, and randomized histories | none | none yet | Held at `80cf76c` ([declaration](docs/declarations/m1.md)) |
| G-027 | held | Call depth is a declared per-task execution budget; native calls preserve logical admission through guest frames or trampolines | G-020 | [ADR-0137](docs/decisions/0137-call-depth-is-a-declared-execution-budget.md) | Held at `57a1d77` ([declaration](docs/declarations/m0.md)) |
| G-028 | held | A compiler scalability gate at 10K to 1M generated lines: cold check, warm no-op, edits, rename, completion, holes, formatting, cancellation, concurrent clients, memory, latency | G-020, G-021 | [ADR-0171](docs/decisions/0171-quiet-host-measurements-run-on-the-laptop-runner.md), [ADR-0172](docs/decisions/0172-tier-a-cold-open-on-the-laptop-is-scaled-by-the-measured-ratio.md), [ADR-0176](docs/decisions/0176-performance-numbers-are-information-not-doors.md) | Declared under Tier A as it stood at that revision; that declaration stands, and since ADR-0176 a later measurement is reported and reopens nothing. The 1M-line measurement is reported for the Foundation Baseline, not this row. Held at `80cf76c` ([declaration](docs/declarations/m1.md)) |
| G-029 | open | A whole-language cost model covers assignment, passing, sends, transfer, slicing, strings, hashing, maps, spawn, actors, suspension, cleanup, attenuation, foreign calls, and fallback | G-051, G-052 | [cost model](docs/design/memory.md#cost-model) | Docs separate semantic complexity from optimization; the profiler and `explain-memory` expose dynamic cliffs |
| G-030 | held | The semantic-predictability study's executable foundation: 16 unfamiliar snippets with fixed answer keys for calls and UFCS resolution, copies and moves, effects, suspension, cancellation, cleanup and transfer; the six-reader study itself is G-136 | G-055 | [ADR-0166](docs/decisions/0166-the-reader-study-gates-the-public-preview.md) | Held at `80cf76c` ([declaration](docs/declarations/m1.md)) |
| G-031 | held | A prefix-typability query answers whether a truncated buffer can still extend to a well-typed program, incrementally on the query spine, and is served through `serve`, MCP and the LSP completion context beside `expectedType`, `holes`, `fits` and `contextFor` | G-021, G-028 (hold) | [ADR-0023](docs/decisions/0023-theory-first.md) §5, [ADR-0029](docs/decisions/0029-marked-core.md) | Possible carries a completion witness, impossible a sound negative argument, unknown neither; `compiler-cancelled` and the other typed stops are operation failures, not typability verdicts; `compiler-program-limit` is a verdict on the sources under the profile ([ADR-0177](docs/decisions/0177-three-kinds-of-compiler-limit.md)), and it still says nothing about whether the prefix can extend. Held at `80cf76c` ([declaration](docs/declarations/m1.md)) |
| G-040 | held | Two-phase `inout` evaluation: callee and ordinary arguments left to right, then exclusive access, overlap validation, and the call | G-020, G-021, G-046 (hold) | [ADR-0136](docs/decisions/0136-six-ergonomic-changes-close-the-syntax-faucet.md) | Held at `80cf76c` ([declaration](docs/declarations/m1.md)) |
| G-041 | held | Import aliases are optional: `import std.fs` binds `fs`; `as` stays for renames; collisions are errors | G-020, G-021, G-046 (hold) | [ADR-0136](docs/decisions/0136-six-ergonomic-changes-close-the-syntax-faucet.md) | Held at `80cf76c` ([declaration](docs/declarations/m1.md)) |
| G-042 | held | `if let` and `while let` bind on a refutable pattern; the expression is evaluated once and `match` stays the exhaustive construct | G-020, G-021, G-046 (hold) | [ADR-0136](docs/decisions/0136-six-ergonomic-changes-close-the-syntax-faucet.md) | Held at `80cf76c` ([declaration](docs/declarations/m1.md)) |
| G-043 | held | Enum variants carry positional or labeled payloads, never both in one variant, with the same labels in construction and patterns | G-020, G-021, G-046 (hold) | [ADR-0136](docs/decisions/0136-six-ergonomic-changes-close-the-syntax-faucet.md) | Held at `80cf76c` ([declaration](docs/declarations/m1.md)) |
| G-044 | held | Struct updates use `Type(..base, field: replacement)`: base first and once, replacements left to right, one constructor layout; implemented | G-020, G-021, G-046 (hold) | [ADR-0136](docs/decisions/0136-six-ergonomic-changes-close-the-syntax-faucet.md), [ADR-0156](docs/decisions/0156-struct-updates-start-with-the-base.md) | Held at `80cf76c` ([declaration](docs/declarations/m1.md)) |
| G-045 | held | Ordering chains of `<`, `<=`, `>`, `>=` evaluate each operand once and short-circuit left to right | G-020, G-021, G-046 (hold) | [ADR-0136](docs/decisions/0136-six-ergonomic-changes-close-the-syntax-faucet.md) | Held at `80cf76c` ([declaration](docs/declarations/m1.md)) |
| G-046 | held | Named `interface` declarations with explicit `conform`; requirements and implementations are ordinary UFCS functions; one conformance per pair per package graph; requirements may carry authority ceilings | G-020, G-021, G-022, G-023 (hold), G-024 (hold), G-025 (hold), G-026 (hold), G-027 (hold), G-028 (hold) | [ADR-0133](docs/decisions/0133-an-interface-is-conformed-to-explicitly.md) | Held at `80cf76c` ([declaration](docs/declarations/m1.md)) |
| G-047 | held | Stored and returned function types carry effect rows; by-value and `read` parameter callbacks stay capture-polymorphic; a bare stored or `inout` `fn` is authority-free unless a row is written or inferred | G-020, G-021, G-046 (hold) | [ADR-0037](docs/decisions/0037-surface-forks.md) §4 | Held at `80cf76c` ([declaration](docs/declarations/m1.md)) |
| G-048 | held | `Int8` to `Int128` and `Uint8` to `Uint128` with `Int` as `Int64` and `Byte` as `Uint8`; trapping arithmetic, explicit checked conversions, wrapping and saturating families, and `& \| ^ ~ << >>` in the grammar | G-020, G-021, G-046 (hold) | [ADR-0134](docs/decisions/0134-systems-numerics-and-bytes-are-ordinary-types.md), [ADR-0157](docs/decisions/0157-numeric-domains-preserve-their-values.md) | Held at `80cf76c` ([declaration](docs/declarations/m1.md)) |
| G-049 | held | `Bytes` is a first-class value type: contiguous, O(1) slicing, COW mutation, explicit UTF-8 conversion, endian APIs, bulk I/O, call-bounded native views; indexing yields `Byte` | G-020, G-021, G-046 (hold) | [ADR-0134](docs/decisions/0134-systems-numerics-and-bytes-are-ordinary-types.md) | Held at `80cf76c` ([declaration](docs/declarations/m1.md)) |
| G-050 | held | `Float32` and `Float64` expose raw IEEE behavior beside finite `Float` | G-020, G-021, G-046 (hold) | [ADR-0134](docs/decisions/0134-systems-numerics-and-bytes-are-ordinary-types.md) | Held at `80cf76c` ([declaration](docs/declarations/m1.md)) |
| G-051 | held | A compiler-derived `Transfer` property replaces the blanket `T: Data` crossing rule: `Data` copies, transferable resources move, task-bound resources are rejected, capabilities delegate or move; native resources are task-bound by default | G-020, G-021, G-046 (hold) | [ADR-0132](docs/decisions/0132-a-resource-may-move-between-tasks-atomically.md) | Held at `80cf76c` ([declaration](docs/declarations/m1.md)) |
| G-052 | held | Task sends are value-semantic and copy costs are visible: unique last-use storage moves, otherwise a copy, and semantics never depend on which | G-020, G-021, G-046 (hold) | [ADR-0132](docs/decisions/0132-a-resource-may-move-between-tasks-atomically.md) | Held at `80cf76c` ([declaration](docs/declarations/m1.md)) |
| G-053 | held | `declared` and `inferred` stay separate fields in compiler APIs, manifests, docs, and diffs; widening a ceiling breaks an interface, newly exercising headroom is an audit event | G-020, G-021 | [ADR-0080](docs/decisions/0080-uses-projects-nominal-captures.md) | Held at `80cf76c` ([declaration](docs/declarations/m1.md)) |
| G-054 | held | No `async`, `await`, or `nosuspend`; suspension, cancellation points, queue waits, and native dirty calls are visible in hover, trace, and profiler; non-suspending predicates are compiler-checked, not written | G-020, G-021 | [ADR-0005](docs/decisions/0005-colorless-concurrency.md) | Held at `80cf76c` ([declaration](docs/declarations/m1.md)) |
| G-055 | held | The syntax faucet closes after D17: no `and`/`or`/`not`, block comments, labeled breaks, loop values, glob imports, general operators, raw-pointer syntax, annotations, or alternate spellings before the baseline | G-020, G-021, G-040, G-041, G-042, G-043, G-044, G-045 | [ADR-0136](docs/decisions/0136-six-ergonomic-changes-close-the-syntax-faucet.md) | Held at `80cf76c` ([declaration](docs/declarations/m1.md)) |
| G-056 | held | Library and interface gaps close before grammar grows: grouped-map update, entry APIs, deque drains, heap discoverability, iterator interfaces, ranges, builders, graph algorithms, discard ergonomics | G-020, G-021, G-046 (hold) | [ADR-0165](docs/decisions/0165-list-any-stops-at-the-first-match.md) | Held at `80cf76c` ([declaration](docs/declarations/m1.md)) |
| G-057 | held | One standard conversion interface is used by `try` when `E` must become `E2`; no compiler-only list of error types | G-020, G-021, G-046 (hold) | [ADR-0133](docs/decisions/0133-an-interface-is-conformed-to-explicitly.md) | Held at `80cf76c` ([declaration](docs/declarations/m1.md)) |
| G-058 | held | `wzi test` reports coverage of the program under test: execution and branch coverage keyed by bytecode site and mapped back to source spans, then semantic failure-path coverage over the compiler's own catalogue of failure sites, and a deterministic single-fault matrix driven by the existing `SimulationDriver` | G-020, G-021, G-027 | none yet | Held at `80cf76c` ([declaration](docs/declarations/m1.md)) |
| G-080 | held | Prior security fixes are regression gates: root and symlink confinement, secure versus deterministic randomness, trace redaction, bounded protocol input, formatter bounds, authority laundering, allocator invariants | none | none yet | Held at `57a1d77` ([declaration](docs/declarations/m0.md)) |
| G-091 | held | One unified failure-domain table: sixteen failure rows against what dies, cleanup, payload, replay, and catch, convert, or restart rights | none | [ADR-0130](docs/decisions/0130-a-bug-kills-a-fault-domain-and-a-supervisor-reports-it.md) | Held at `57a1d77` ([declaration](docs/declarations/m0.md)) |
| G-092 | open | Ownership transfer is cancellation-atomic: at every handoff exactly one side owns the value, and cancellation, panic, close, supervisor failure, or retirement cannot duplicate or lose it | G-051 | [ADR-0132](docs/decisions/0132-a-resource-may-move-between-tasks-atomically.md) | Exhaustive model tests across rendezvous and buffered channels, spawn arguments and results, mailboxes, and native resources: at every transition of the four-state model, under cancellation, rejection, channel closure, panic, task-result abandonment and cleanup, exactly one owner holds the value and its resource obligation is discharged exactly once; eventual delivery is not the property, copied data, moved resources and delegated capabilities keep their distinct modes, and no endpoint or session-type surface returns |
| G-110 | open | Four permanent crucibles judge every feature: the algorithm corpus, a package and interop application, a backend artifact store, and the compiler itself | none | none yet | Every identity claim has at least one real program pressing on it; toy snippets supplement, never replace |
| G-120 | open | Core is extended before each semantic feature ships: numerics, `Bytes`, interfaces, effect rows, two-phase `inout`, conditional patterns, transfer, supervision, attenuation, foreign evidence, actors, graph handles | none | [ADR-0085](docs/decisions/0085-the-core-gate-is-an-executable-relation.md) | Every lowered construct has total elaboration, rules, and a corpus program that runs it before it enters an accepted corpus ([ADR-0200](docs/decisions/0200-the-integrator-declares-m2-on-what-a-tier-runs.md)) |
| G-122 | held | The cross-feature interaction matrix is created in M0 and maintained from M1 on across the eight mandatory intersections | none | none yet | Held at `57a1d77` ([declaration](docs/declarations/m0.md)) |
| G-135 | held | Concurrent work is partitioned by lane: a roadmap row carries a status, a lane owns disjoint repository paths and the ready rows it is working, and a shared surface has one holder at a time | none | [ADR-0144](docs/decisions/0144-concurrent-work-is-partitioned-by-lane.md) | Held at `80cf76c` ([declaration](docs/declarations/m1.md)) |

#### M1 delivery stages

These stages map M1's completion to its acceptance. They do not change a row's start
prerequisites or substitute for its declaration. The release delegate
[ADR-0167](docs/decisions/0167-the-integrator-declares-m1-rows-as-release-delegate.md) names
declared M1-S1 to M1-S8 qualified at `80cf76c`
([declaration](docs/declarations/m1.md)).

| Stage | Delivers | Rows and implementation owner | Requires for exit | Observable exit and evidence |
| --- | --- | --- | --- | --- |
| M1-S1 | Foundation qualification and explicit interfaces | G-020 through G-028 and G-046; semantics owns compiler state, execution owns runtime references, source owns crucible programs | G-020, G-021, G-022, G-023, G-024, G-025, G-026, G-027, G-028, G-046 | Current-source invariants, wrong-transform controls, budget/cancellation/publication checks, unsafe-path coverage, eight interface crucibles with backend attribution and applicable unattended reports; Tier A kept its thresholds through the M1 declaration and Tier B's measurement remains M3, both information since [ADR-0176](docs/decisions/0176-performance-numbers-are-information-not-doors.md); eligible batch declarations |
| M1-S2 | Exact numerics, raw floats and Bytes on current execution paths | G-048, G-049, G-050; source owns literals, semantics owns domains, execution owns representations | M1-S1 | Independent boundaries, signed minima/unsigned maxima, explicit conversion errors, overflow families, endian and bit operations, raw transport/arithmetic distinction, O(1) slices and COW twins, byte I/O, costs and closed artifact versions; tests span constants and every admitted backend |
| M1-S3 | Callable rows, all six D17 forms, derived JSON and error conversion | G-040 through G-047, G-057 and ADR-0027; source owns syntax/library source, semantics owns checked contracts, execution owns lowering and cleanup | M1-S1, M1-S2 | Paired callable programs through two generic layers and a module boundary; six-form corpus and formatter reconciliation; ordinary std.json with consumed standard-source registry and checked private codecs; recursive/generic, wide/byte/optional JSON; coherent authority-free ConvertsTo on Err only; integrated serializer, middleware and AST-transform programs |
| M1-S4 | Atomic current-task transfer and visible value costs | G-051, G-052 and M1 stages of G-029/G-092; semantics owns classification, execution owns handoffs and observations | M1-S1, M1-S2 | Independent sender-owned/in-flight/receiver-owned/retired model; rendezvous, buffers, spawn arguments/results and abandonment under cancellation, panic, rejection, closure and cleanup; exactly one resource owner and exactly-once cleanup; unique/aliased twins have equal values and correctly distinct move/copy/promote reports |
| M1-S5 | Position-sensitive queries and consistent developer explanations | G-031, G-053, G-054, G-058; semantics owns producers/frontends, execution owns coverage/fault evidence | G-028, G-027 | Prefix possible carries a clean append-only witness, impossible names a sound admitted rule, unknown names a reason; exact input/revision/profile identity and typed stops; context includes ownership/cleanup/authority/suspension; one catalogue serves tools and paired 10K/100K latency qualifies; four authority transitions; source-linked quantum, park/wake, cancellation and current host-callback observations with bounded trace/profiler reports and explicit backend/completeness limits; guest fault rendering, deterministic replay and publication twins with explicit unassessed results |
| M1-S6 | Algorithm, compiler and backend-shaped programs plus the study's executable keys | G-030, G-056 and M1 stage of G-110; source owns programs, integrator assembles independent reviews and key results | M1-S2, M1-S3, M1-S4, M1-S5, G-055 | All 150 algorithm dispositions refreshed, at least 76 faithful complexity-appropriate solutions independently reviewed with equivalent Go/Rust/Python programs and size/readability/allocation/diagnostic/correctness evidence; compiler rehearsal and failure-injected backend artifact program; 16 unfamiliar snippets whose fixed executable keys agree on every admitting backend, with the six-reader study recorded as G-136 |
| M1-S7 | Core, interaction and documentation closure for every shipped feature | M1 stage of G-120 and G-122; integrator coordinates each representation owner | M1-S2, M1-S3, M1-S4, M1-S5 | Core rules, total elaboration, fixtures and index coverage precede each feature's accepted-corpus admission; interaction cells and canonical spec/design pages agree; runnable examples, documentation tests, generated references and site checks pass |
| M1-S8 | Reviewable M1 declaration packet | G-055, G-135 and the M1 gate; integrator assembles, independent reviewers review, the owner or the named release delegate declares | M1-S1, M1-S2, M1-S3, M1-S4, M1-S5, M1-S6, M1-S7, G-055, G-135 | Clean revision and pinned toolchain; clause-to-implementation/test/evidence mapping; immutable contracts/digests and cumulative scope reviews; applicable merge/unattended manifests, backend attribution and limitations; G-030's executable keys and reconciled law, with G-136 recorded as a limitation; batch declarations. Missing qualification evidence keeps sign-off pending |

#### Later stages of M1 obligations

The full standing rows remain open after their M1 stage qualifies. Later stages extend
the same contract; they do not replace or retroactively certify M1 evidence.

| Obligation | M1 evidence boundary | Later delivery and retained acceptance |
| --- | --- | --- |
| `G-048/G-049/G-050` numeric and byte boundaries | Current constants, execution, supported I/O and admitted artifacts | G-077: exact C layouts, call-bounded byte views, SQLite/zstd or equivalent, callbacks and exports; G-078: Wasm canonical values/resources, bit and API parity; unsupported representations refuse |
| `G-047/G-051` callable and transfer consumers | Current captures, generic storage, tasks, channels and resources; no delegation claim | G-070: scoped capability possession/delegation and capture; G-073/G-074: actual package interfaces; G-077/G-078: foreign callbacks/resources and affinity; each extends the paired callable and ownership corpus |
| `G-053` authority facts | Separate inferred exercise, declared ceiling and uncertainty in compiler/tool results | G-073/G-074/G-076: real package manifests, update auditing and interface compatibility across all four transitions |
| `G-054` execution observations | Current task scheduling, actual waits, cancellation checkpoints and synchronous host callbacks, with shared static facts and source-linked trace/profiler reports | G-077: actual foreign dirty calls, blocking and affinity; G-078: component-call execution and boundary behavior; each adds real boundary programs and extends the same observation contracts |
| `G-029` cost model | Assignment, passing, sends, transfer, slicing, strings, hashing, maps, spawn, suspension, cleanup and current fallback | G-070 attenuation; G-077/G-078 foreign calls and boundary fallback; G-090 supervision and G-094 actors; each adds documented semantic complexity and observed optimization costs |
| `G-092` handoff matrix | Current rendezvous/buffered channels, spawn and task results, including abandonment | G-070 delegated capabilities; G-077/G-078 native/component resources; G-090 supervisor failure and retirement; G-094 mailboxes; all extend the four-state model and abnormal-exit corpus |
| `G-110` permanent crucibles | Algorithms, compiler rehearsal and executable backend artifact program | M2-S5: actual package and interop application; M4: production self-hosting and fixed point; all four continue judging later features |
| `G-120` Core | Every M1 lowered construct before accepted-corpus admission | G-070 attenuation, G-077/G-078 foreign evidence, G-090 supervision, G-094 actors and G-096 graph handles; each adds rules, fixtures and index coverage before it ships |

### M2: Authority, package, and interop vertical slice

M2 is exactly the former v0.3 exit gate: a sandboxed third-party package can be
installed, capability-audited, and run with attenuated authority end to end. It begins
only after M1 holds, and its own entry gate is the G-072 threat model: attenuation code
does not land before its authority semantics have been attacked.

**Capability runtime (root bootstrap held; attenuation is G-070)**: `fn main(caps: Caps)`
receives the root capability the authorizing launch minted, on every backend, standing
for exactly what the check needed and the flags covered
([ADR-0123](docs/decisions/0123-a-root-grant-is-what-was-checked-and-permitted.md)).
Above the root, attenuation (`fs.read_only(caps, path)`),
capability-taking standard-library operations and scoped launch grants are built
([docs/design/authority.md](docs/design/authority.md)); [STATUS.md](STATUS.md) says where they stop.
Portable bytecode v1 refuses the capability entry; `fn main()` and the programs under `examples/v0.1/` and `examples/v0.2/`
stay ambient. A conventional host
runs open by default, audit mode reports, and restricted mode mints only scoped grants;
ordinary `wzi run` never prompts
([ADR-0129](docs/decisions/0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md)).

**Package manifests auto-derived from capture summaries**: `wzi capabilities` is built in
both halves (what running it can do, what its public API can cause, each effect naming
where it comes from), with full-authority-equivalent effects called out rather than
listed as peers. Its compiler inputs are now nominal and complete. The reproducible
package model (G-073), install-time diffs with `allow`, `warn`, and `deny` policies
(G-074), sandboxed build plugins in place of lifecycle scripts (G-075), and provenance
beyond authority deltas (G-076) are this milestone. Effect-aware semver and
`diff_certificate` ([ADR-0034](docs/decisions/0034-effect-versioning.md)) ride the same
manifest: the registry listing and the install diff carry **declared beside inferred**,
the way `wzi effects` already does, and `interface_diff` widens from effect-breaking to
clause-breaking so every public clause carries the compatibility rule. `fip` is inferred
and displayed, checked identically on every backend
([ADR-0040](docs/decisions/0040-fip-compatibility.md)), and
`error[ambient-across-boundary]` refuses a `pub` item in an imported package that reaches
ambient authority ([ADR-0039](docs/decisions/0039-ambient-boundary.md)), with a
capability-passing program promoted out of `examples/future/` into the running corpus
the day attenuation lands.

**Two foreign boundaries** ([ADR-0128](docs/decisions/0128-there-are-two-foreign-boundaries.md)).
The component boundary ([ADR-0026](docs/decisions/0026-interop-components.md)) is also
the Wasm backend: a Wizzy program *is* a component, receives only explicit imports and
capabilities, and may be simulated with replacement capabilities. M2 builds the hosting half:
a Wizzy program instantiates a component and calls it. The backend half is not started: CI
type-checks `wizc` for `wasm32-unknown-unknown` with `cargo clippy` and warnings denied, which
generates no code, nothing emits Wasm from Wizzy, and the executable Wasm smoke row of the memory
benchmarks is still outstanding ([benchmarks/memory/README.md](benchmarks/memory/README.md)). Beside it, the native C-ABI
boundary is a declarative binding contract with a generated safe wrapper; ordinary source
never manipulates raw pointers, native modules are `trusted-native`, and unclassified
opaque native code is full-authority-equivalent. Every foreign call exposes its evidence
class (`proved`, `trusted-native`, `opaque-native`, `component-enforced`) in the compiler
queries, `wzi capabilities`, the manifest, the lockfile, and the docs (G-079).

**The standard library's outer ring** ([ADR-0028](docs/decisions/0028-stdlib-scope.md)),
each minting capability shipping with its simulated twin. It brings `std.secrets` (G-134),
the secure source `std.random` is not, under its own effect `secrets` so a manifest tells
a replayable draw from a secret, together with the redacted `Secret` holder and the
ordinary-Wizzy `std.crypto` digests
([ADR-0139](docs/decisions/0139-secrets-are-minted-under-their-own-effect.md)); it lands
before `net` does, because the first network service will need a session token and must
not reach for the replayable name ([prelude inventory](docs/spec/prelude-inventory.md)).

**Named downstream test surfaces:** Courier, Conclave, and Charter are future application
tests for the existing G-110 backend and package/interop crucibles once their required
Wizzy capabilities are built. Their specifications can supply bounded standalone language
fixtures while the applications remain gated. M1 and the G-072 entry still precede host
implementation; the [M2 delivery stages](#m2-delivery-stages) order the shared foundations.

| Project and requirement owner | When the application becomes a useful test surface | What it exercises |
| --- | --- | --- |
| [Courier acceptance](https://github.com/wizards-ecosystem/wizards-courier/blob/main/docs/acceptance.md) | Once its WC gate capabilities coexist in one pinned revision: scoped processes and filesystem operations (M2-S2), secrets and HMAC (M2-S3), TCP (M2-S4), and the host/data semantics of G-081. Its first transport is TCP; HTTP and SQLite are not prerequisites. | Exact argv, cwd, and replacement environment; owned children and cancellation; live pipes and JSON/NDJSON framing; authenticated private IPC; durable append, flush, locks, and atomic replacement; deadlines, restart reconciliation, process identity, and path containment. Queue leases and job policy remain Courier code. |
| [Conclave acceptance](https://github.com/wizards-ecosystem/wizards-conclave/blob/main/docs/acceptance.md) | Once its WZ gate capabilities coexist in one pinned revision: process ownership and TCP, ordinary-Wizzy HTTP and JSON/NDJSON (G-070/G-081), byte hashing (G-134), and a standalone package that runs on clean Windows without Rust (G-073). | Bounded HTTP requests and responses, split UTF-8 and malformed NDJSON, CLI/HTTP parity, process cancellation and descendants, durable event recovery, and file containment. As G-090 lands, request failure injection also exercises supervision. Review policy, vendor workflows, and replay rules remain Conclave code. |
| [Charter build plan](https://github.com/wizards-ecosystem/wizards-charter/blob/main/docs/plan.md) | After the full M2 authority, package, and interop exit gate plus outbound HTTP, as Charter's own gate requires. Its record codec comes before providers and the Assess, Form, and Conform workflows. | Deterministic versioned JSON and retained provenance; concurrent provider deadlines, bounded retries, rate limits, and malformed or application-error HTTP responses; narrowed provider authority and secrets that redact and cannot serialize. Locked dependencies and attributable authority diffs exercise G-073/G-074; evidence, verdicts, and repository standards remain Charter code. |

The [Foundation acceptance mapping](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/consumer-foundation-acceptance.md)
indexes every Courier WC and Conclave WZ identifier under existing rows and preserves the
trusted-core and ordinary-library split. Charter's linked plan owns its requirements;
the consumer reference is not a Charter acceptance record. These projects add no fifth
crucible and no application-specific builtins. Ink owns bounded standalone language
fixtures; the owner will write the applications. No external corpus-green result,
project delivery, or notification is an Ink prerequisite or assignment. Consumer
qualification, baseline, and public gates stay separate; naming a test surface opens
none of them.

**Supervision (G-090) lands here.** The owner decided on 2026-09-06 that the first public
preview advertises a long-running network service, which resolves the condition
[ADR-0130](docs/decisions/0130-a-bug-kills-a-fault-domain-and-a-supervisor-reports-it.md)
left open: one request's bug must end one request, so the backend crucible of G-110 can
survive failure injection inside a supervised domain. Actors and their operability stay at
M6.

**Gate:** the G-072 threat model at entry; at exit, every row below holds, the
package and interop crucible of G-110 runs with real dependencies, a sandboxed plugin, a
native C-ABI library, a Wasm component, and locked provenance, and the backend crucible
survives failure injection inside a supervised domain. Where one row's work waits on
part of another's, the order is the [M2 delivery stages](#m2-delivery-stages) below, and
the joint witness at exit is stage M2-S5.

#### M2 delivery stages

The rows of this milestone deliver in stages where one row's work waits on part of
another's. A stage is a named part of its owning row, never a row of its own: a
dependency on a stage names the stage, a row holds only when every stage it owns holds,
and nothing in this table is declared held. `Requires` reads as **Depends on** does,
`(hold)` included. Rows not named here proceed by their own dependency columns in any
order; the stages do not serialize independent M2 work.

| Stage | Delivers | Owning row | Requires | Held when |
| --- | --- | --- | --- | --- |
| M2-S1 | The capability-runtime threat model | G-072 | G-047 (hold), G-051 (hold) | G-072's acceptance |
| M2-S2 | The capability substrate needed before secrets: attenuation from the root `Caps` and capability-taking primitives over filesystem, environment, clocks, randomness, processes and target handles, with possession, delegation, attenuation, capture, task transfer, cleanup, simulation and replay and denied operations for them; owned process, pipe and private-channel primitives that preserve scheduler progress, partial I/O and cancellation; no path from an absent capability to an effect; and the driver request for secret bytes that ADR-0139 adds to ADR-0083 | G-070 | M2-S1 | The non-network share of G-070's acceptance passes on every backend; G-070 itself is not held until M2-S4 holds |
| M2-S3 | `Secret`, `std.secrets` under the effect `secrets` with its seeded simulation twin, and the `std.crypto` SHA-256 and HMAC-SHA256 digests | G-134 | M2-S2 | G-134's acceptance, every clause of which is checkable without a network service |
| M2-S4 | Networking: the `net` capability, sockets, listeners and the HTTP surface, admitted only now so that no session token is ever drawn from `std.random` or an improvised digest | G-070 | M2-S3 | The network share of G-070's acceptance passes on every backend, after which G-070 holds |
| M2-S5 | The joint integration witness: the end-to-end attenuation program, in which a third-party package receives a deliberately narrowed capability, stores a callback that captures it, runs under a scope in open mode and again in restricted mode, performs the operations the grant permits, is refused outside it (FD-11), keeps every capability and resource with exactly one cleanup owner through cancellation and cleanup, never inherits authority its caller holds but did not hand it, and names per operation whether a language check, host enforcement, component isolation, trusted native code or an unsupported boundary stops it; the preview service minting and verifying its session token through `std.secrets` and nothing else, inside a supervised domain; the package and interop crucible of G-110 with real dependencies, a sandboxed plugin, a native C-ABI library, a Wasm component and locked provenance; and the promotion of the capabilities sketch into the running corpus under ADR-0039 | The M2 gate | M2-S4, G-071, G-073, G-074, G-075, G-076, G-077, G-078, G-079, G-090 | The M2 exit gate; it holds no row by itself |

| ID | Status | Decision | Depends on | Record | Acceptance |
| --- | --- | --- | --- | --- | --- |
| G-070 | open | Capability-taking standard-library primitives and ordinary attenuation from the root `Caps` over filesystem, network, environment, clocks, randomness, processes, and target handles | G-072 | [ADR-0009](docs/decisions/0009-layered-authority.md), [ADR-0184](docs/decisions/0184-a-capability-is-a-value-its-minting-module-narrows.md), [ADR-0185](docs/decisions/0185-a-host-wait-is-a-completion-the-driver-reports.md), [ADR-0186](docs/decisions/0186-a-child-process-runs-with-host-authority-and-the-launch-says-so.md), [ADR-0188](docs/decisions/0188-net-is-a-namespace-admitted-at-the-resolved-endpoint.md) | Delivered in two stages of the [M2 delivery stages](#m2-delivery-stages) (corrected 2026-09-07): M2-S2, the capability substrate over filesystem, environment, clocks, randomness, processes and target handles, with possession, delegation, attenuation, capture, task transfer, cleanup, simulation and replay and denied operations, owned process, pipe and private-channel primitives that preserve scheduler progress, partial I/O and cancellation, and no path from an absent capability to an effect; and M2-S4, networking, with owned socket primitives under the same progress, partial I/O and cancellation rules, admitted only after stage M2-S3 has delivered `Secret`, `std.secrets` and `std.crypto`, so no socket, listener or HTTP surface ships before them and the first session token cannot be drawn from `std.random` or an improvised digest. The row holds when both stages hold. The package-level end-to-end program that walks a narrowed grant from a third-party package to the primitive is the M2-S5 witness, not this row's acceptance, and it is what promotes the capabilities sketch into the running corpus under ADR-0039 |
| G-071 | open | Three conventional-host modes: open by default, audit, and restricted; no prompt for ordinary `wzi run`; CI never prompts; Wizard's OS may have no open mode | G-072 | [ADR-0129](docs/decisions/0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md), [ADR-0187](docs/decisions/0187-host-modes-are-launch-flags-and-an-audit-is-a-run-report.md) | CLI, REPL, test, package examples, policy files, and help text agree |
| G-072 | held | A capability-runtime threat model is completed before attenuation lands: confused deputies, over-delegation, closure capture, revocation, path and symlink races, DNS rebinding, serialization, transfer, component imports, native escape, cleanup after cancellation | G-047 (hold), G-051 (hold) | [threat model](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/capability-runtime-threat-model-2026-10-07.md) and [paired fixture contracts](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/capability-runtime-adversarial-fixtures-2026-10-07.md); current controls tested, future boundaries specified | Held at `4d1e997` ([declaration](docs/declarations/m2.md)) |
| G-073 | open | A reproducible package model: manifest, deterministic resolver, exact lock graph, source identity, feature and target resolution, yanks, ownership transfer, offline mode, path dependencies, confusion defense, cache identity | G-072 | [ADR-0189](docs/decisions/0189-a-package-is-a-directory-resolved-by-minimal-version-selection.md) | Clean-machine and offline rebuilds, resolver fuzzing, malicious graph cases, stable lock diffs, and the same graph on the Linux reference host, the other hosts being G-139 ([ADR-0200](docs/decisions/0200-the-integrator-declares-m2-on-what-a-tier-runs.md)); a pinned standalone language package runs without Rust, with executed-program identity bound to its declared source/toolchain/build inputs. `wzi.toml` returns in this row and only here: its parser, strict schema validation that rejects an unknown field, the consumers that read it, its tests, and `wzi new` generating it land in one slice, because a manifest nothing parses is inert configuration |
| G-074 | open | Package and authority diffs inform without forcing open-mode approval; runtime expansion warns by default and policy may deny; code that runs during build needs explicit recorded trust | G-053, G-072, G-073 (hold) | [ADR-0129](docs/decisions/0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md), [ADR-0190](docs/decisions/0190-the-install-diff-has-six-facts-three-dispositions-and-one-hard-line.md) | Policies `allow`, `warn`, and `deny`; noninteractive CI; transitive attribution |
| G-075 | open | Build plugins declare inputs, outputs, environment, tools, network, native compiler access, and determinism class, and run in a capability-restricted sandbox; no lifecycle shell scripts | G-072, G-073 (hold), G-077 (hold) | [ADR-0129](docs/decisions/0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md), [ADR-0191](docs/decisions/0191-a-build-plugin-is-a-wizzy-program-with-a-declared-sandbox.md) | Schema generation, binding generation, and one native library build; undeclared read, write, network, or clock access is denied and diagnosed |
| G-076 | open | Package security beyond authority deltas: checksums, signatures, provenance, compromise response, typosquatting, namespace transfer, mirrors, and malicious updates whose authority set does not change | G-072, G-073 (hold) | [ADR-0129](docs/decisions/0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md), [ADR-0192](docs/decisions/0192-package-integrity-is-identity-signature-and-drill.md) | Threat model and incident drills; the lockfile records evidence class and exact artifacts; policy can require source builds or approved provenance |
| G-077 | open | A generated, trusted native C-ABI boundary from a declarative binding contract covering convention, layout, ownership, transfer, borrow duration, bounds, nullability, callbacks, blocking, affinity, errors, cleanup, and trust class | G-048, G-049, G-072 | [ADR-0128](docs/decisions/0128-there-are-two-foreign-boundaries.md), [ADR-0195](docs/decisions/0195-a-native-binding-is-a-contract-called-through-a-closed-shape-table.md) | SQLite, zstd or an equivalent buffer-heavy library, one callback-heavy API, and C calling a Wizzy export, on the Linux reference host; the Windows and macOS loaders are G-139 ([ADR-0200](docs/decisions/0200-the-integrator-declares-m2-on-what-a-tier-runs.md)) |
| G-078 | open | Wasm components stay the isolated boundary: explicit imports and capabilities only, canonical value and resource types, simulation with replacement capabilities | G-049, G-072 | [ADR-0128](docs/decisions/0128-there-are-two-foreign-boundaries.md), [ADR-0196](docs/decisions/0196-a-component-is-instantiated-with-wizzy-callables-and-nothing-else.md) | One untrusted plugin denied filesystem and network authority, one resource round-trip, one trap contained, and API parity with the native boundary |
| G-079 | open | Foreign-boundary evidence classes `proved`, `trusted-native`, `opaque-native`, and `component-enforced` surface in queries, `wzi capabilities`, manifests, the lockfile, docs, audit mode, and diagnostics | G-072, G-077 (hold), G-078 (hold) | [ADR-0128](docs/decisions/0128-there-are-two-foreign-boundaries.md), [ADR-0197](docs/decisions/0197-evidence-is-a-set-a-wrapper-cannot-shrink.md) | A reader sees exactly where type, authority, simulation, memory isolation, and crash containment stop |
| G-081 | open | Boring host and data semantics: non-UTF-8 and Windows paths, symlinks, case, line endings, encodings, monotonic and wall time, signals, process lifecycle, endianness, stable serialization and hashing, error mapping; and the user-facing file surface is an owned, bounded, handle-based stream, not whole-file reads only | none | [ADR-0184](docs/decisions/0184-a-capability-is-a-value-its-minting-module-narrows.md), [ADR-0185](docs/decisions/0185-a-host-wait-is-a-completion-the-driver-reports.md) | A target matrix with differential host fixtures, run on the Linux reference host with the other hosts under G-139 ([ADR-0200](docs/decisions/0200-the-integrator-declares-m2-on-what-a-tier-runs.md)), covers exact argv/cwd/replacement environment, child/descendant lifetime and identity, signals, live byte streams and timers, opened-handle paths/metadata, private creation, locks, append/partial writes, file/directory sync, replacement, removal and mkdir; ordinary-library JSON/framing, HTTP, dates and digest/MAC have bounded conformance; failures, uncertainty and unsupported fault models stay explicit; Wizard's OS has no assumed ambient root, environment or wall clock. A linear `File` resource opened, read with a caller-bounded maximum, written with explicit partial writes and structurally closed exactly once carries the streaming half, with normal return, failing `try`, panic, cancellation, resource limit and termination all closing a live handle; a large-file crucible transforms an input far larger than memory in fixed chunks, verifies the exact output, and retains measured peak working memory that stays flat as the input grows |
| G-082 | open | A platform seam for Wizard's OS: host tooling and shipped runtime have distinct dependency budgets, host effects go through one target driver, and a `no_std` plus `alloc` runtime path is preserved; the OS receives a core Wasm module as a backend output format whose imports map onto that driver, while the Component Model stays the only foreign trust boundary (decided 2026-09-06 under [ADR-0128](docs/decisions/0128-there-are-two-foreign-boundaries.md)) | none | [ADR-0199](docs/decisions/0199-two-drivers-two-budgets-one-deferred-output.md) | Host and OS driver contracts for handles, ring I/O, monotonic time, console, spawn, and the bootstrap channel; no fake environment or filesystem-root APIs; the two budgets are enforced by `scripts/os_handoff_gate.py` and the request set is `TargetDriver`'s items ([ADR-0199](docs/decisions/0199-two-drivers-two-budgets-one-deferred-output.md)); the core module itself is G-138 |
| G-083 | open | Library gaps with recorded programs close without grammar: `(a..b).reversed()` returns an opaque `Stride` that `for` accepts, `map(Range, f)`, and WZA-015's small prelude gaps `pow`, `List.remove(i)` and `Set.to_list()`. `for` over `Iterator` conformers waits for packages, and `step_by` for a program | none | [ADR-0178](docs/decisions/0178-standard-library-gaps-are-decided-per-gap.md) | LC10 and LC238 can drop their subtraction on every backend; an empty range reversed runs zero times; a reversed inclusive range ending at `Int`'s maximum terminates; `xs[r.reversed()]` is refused |
| G-134 | open | `std.secrets` joins the minting core under the effect `secrets`, a sibling of `random` that never rolls up under it: `token`, `int`, `wrap`, fixed-time `equal`, explicit `expose`, and the opaque `Secret` holder that renders `<redacted>`, has no `==`, cannot key a map and is zeroed when freed, with a seeded simulation twin; `std.crypto` SHA-256 and HMAC-SHA256 in ordinary Wizzy; `bytes` follows G-049 | G-072 | [ADR-0139](docs/decisions/0139-secrets-are-minted-under-their-own-effect.md), [ADR-0184](docs/decisions/0184-a-capability-is-a-value-its-minting-module-narrows.md) | Stage M2-S3 of the [M2 delivery stages](#m2-delivery-stages), requiring stage M2-S2 of G-070 and not the whole of that row (corrected 2026-09-07). Manifests and `wzi capabilities` list `secrets` apart from `random` and as minted; `{secret}`, `wzi` output, traces, diagnostics and test failures render `<redacted>`; `==` on a `Secret` is `error[secret-equality]` naming `secrets.equal`; both backends replay the twin under `--seed` while two production runs differ; a trace holding a `secrets` reply is written owner-only; the FIPS 180-4, RFC 6234 and RFC 4231 vectors pass whole and incrementally on every backend. The preview service's use of that token, minted and verified through `std.secrets` and nothing else, is the M2-S5 witness, not a clause this row waits on |
| G-090 | open | One `supervise`-class construct returns a structured outcome; a panicking child terminates, runs shielded cleanup, discards private state, and reports its chain; policies are propagate, convert, restart, or stop; panics stay uncatchable | G-091, G-134 (hold) | [ADR-0130](docs/decisions/0130-a-bug-kills-a-fault-domain-and-a-supervisor-reports-it.md), [ADR-0198](docs/decisions/0198-a-supervised-body-is-a-task-and-its-fault-is-a-value.md) | Request handler, plugin, nested supervisor, resource cleanup, cancellation, and repeated-crash tests; the actor case joins at M6 |
| G-098 | open | Runtime benchmarks broaden to parsing, HTTP, crawls, compression, compiler-like graphs, strings, maps, interfaces, channels, startup, size, RSS, and latency on the Linux reference host; the actor workload joins G-094 and the other hosts are G-139 ([ADR-0200](docs/decisions/0200-the-integrator-declares-m2-on-what-a-tier-runs.md)) | none | [ADR-0176](docs/decisions/0176-performance-numbers-are-information-not-doors.md) | Raw per-machine records are retained and reported as comparisons on a named machine, with no pass mark; the seven-workload record stays evidence for its exact workloads and never becomes a broad claim against Go |

### M3: Foundation and Bootstrap Baseline

M3 declares the Foundation and Bootstrap Baseline: a tested internal language level after
which serious first-party Wizzy code, the production self-hosted compiler, durable
libraries, and Wizard's OS userland work intended to survive may begin
([ADR-0126](docs/decisions/0126-stability-is-earned-in-stages.md)). A pinned project
remains reproducibly buildable from that point, and later changes receive supported
migration; nothing before it owes anyone a migration.

**Gate:** [Gate 1: Foundation and Bootstrap Baseline](docs/launch/readiness.md#gate-1-foundation-and-bootstrap-baseline).
The former v0.3 exit gate enters it as one checkbox: the M2 package slice held. The
prerequisite Core half already satisfies
[ADR-0085](docs/decisions/0085-the-core-gate-is-an-executable-relation.md); the gate
record is immutable and names commit, toolchain, language level, corpus, evidence status,
known limitations, and migration policy.

The internal migration rehearsal is a disposable candidate-corpus exercise using real
diagnostic fixes, before/after compiler checks, and transactional rollback evidence. It
does not declare a supported language level. G-111 records the first supported internal
level; G-116 builds the persistent compatibility modes and cross-level package machinery
against that baseline before a supported transition or the public preview. Rehearsal
fixtures do not create an earlier compatibility epoch
([ADR-0126](docs/decisions/0126-stability-is-earned-in-stages.md#migration-status)).

| ID | Status | Decision | Depends on | Record | Acceptance |
| --- | --- | --- | --- | --- | --- |
| G-111 | open | The Foundation and Bootstrap Baseline is declared once every M0 record is reconciled, M1 and M2 hold, Core covers every shipped construct, the major claims are audited, one internal migration rehearsal has run, and all four crucibles pass | G-070, G-071, G-072, G-073, G-074, G-075, G-076, G-077, G-078, G-079, G-081, G-082, G-083, G-090, G-098, G-134 | [ADR-0126](docs/decisions/0126-stability-is-earned-in-stages.md) | An immutable gate record naming commit, toolchain, language level, corpus, evidence status, limitations, and migration policy |
| G-116 | open | Language levels and migrations exist before the preview: manifest level, toolchain pin, old-level parser and checker mode, `wzi fix` migration, ordered `wzi migrate` only where needed, cross-level package policy, compatibility corpus | G-111 | [ADR-0126](docs/decisions/0126-stability-is-earned-in-stages.md) | The self-hosted compiler or a comparably large corpus migrates through a rehearsed synthetic breaking change |
| G-121 | open | Central laws rise above `specified` before strong claims, in order: authority and manifest soundness, value semantics and exclusivity, transfer and cleanup, supervision and quiescence, T5 under multicore, simulation adequacy; no theorem blocks a preview by existing on the list | none | [ADR-0042](docs/decisions/0042-theory-sequencing.md) | A public formal claim waits for its evidence level; central preview claims get a retained `argued` case and an adversarial test matrix, and the `mechanized` class gates the strongest wording |

## v0.4: Self-hosting (M4)

- Self-hosted lexer → parser → full compiler (`wzi build compiler.wzi`; A builds B builds
  C, B ≡ C). **Gated on the declared Foundation Baseline and a language level**, not on a
  calendar and not on one full version of stability
  ([ADR-0126](docs/decisions/0126-stability-is-earned-in-stages.md)): the freeze point is
  the baseline, a form that compiles there has its spelling and meaning frozen for that
  level, and the syntax faucet closes under
  [ADR-0136](docs/decisions/0136-six-ergonomic-changes-close-the-syntax-faucet.md) after
  D17's six forms, so the interval a compiler written in Wizzy needs is the interval the
  baseline creates. The memory half is closed: the deferred-drop path conforms to
  ADR-0018. Self-hosting closes the compiler and the first-party tools, not the runtime:
  the low-level runtime and code-generation substrate may stay Rust, and the last Rust
  stage 0 is frozen as an auditable seed rather than maintained as a second production
  compiler ([ADR-0127](docs/decisions/0127-self-hosting-closes-the-compiler-not-the-runtime.md)).
  Removing a spelling the language never accepted does not move the baseline
  ([ADR-0118](docs/decisions/0118-unreleased-migrations-close-with-their-spelling.md)).
- `wzi build compiler.wzi` needs an executable, so ahead-of-time native (G-109) and the value
  layout it builds on (G-108) come before the fixed point ([ADR-0180](docs/decisions/0180-two-engines-with-separate-jobs.md)). Neither is M1 or M2 work.
- Reproducible builds: the deterministic resolver, source and artifact hashes, toolchain
  identity, target matrix, and reproducibility logs are what make the fixed point a
  retained fact rather than a one-time observation.
- Re-homed from the old deferred list: sized and unsigned integers are M1 under
  [ADR-0134](docs/decisions/0134-systems-numerics-and-bytes-are-ordinary-types.md); the
  native C ABI is M2 under
  [ADR-0128](docs/decisions/0128-there-are-two-foreign-boundaries.md); graph domains are
  M6 under [ADR-0131](docs/decisions/0131-identity-lives-in-an-owned-graph-domain.md), a
  third route beside the refused cycle collector and the regions ADR-0032 once held out;
  refinement and contract checking and metaprogramming (typed derives first) are deferred
  from active scope under [Roadmap subtraction](#roadmap-subtraction). A cycle collector
  for ordinary values remains refused.

| ID | Status | Decision | Depends on | Record | Acceptance |
| --- | --- | --- | --- | --- | --- |
| G-108 | open | How values are laid out in memory: an aggregate's fields live in one block, and a list of copyable values is flat. Both engines gain, and the gain is unmeasured | G-111 | [ADR-0180](docs/decisions/0180-two-engines-with-separate-jobs.md) | Every corpus program keeps its output, panic text and cleanup order on both engines, every guest counter law holds, and a comparison on a named machine is reported |
| G-109 | open | Ahead-of-time native: `wzi build` produces a standalone executable, monomorphized under [ADR-0012](docs/decisions/0012-generics-in-v01.md), with runtime helpers instead of VM fallbacks, and tasks; its record names how the portable image is requested | G-108, G-111 | [ADR-0180](docs/decisions/0180-two-engines-with-separate-jobs.md) | The corpus and the benchmark programs build to executables that run on a machine without `wzi` and agree with the VM on output, panics and cleanup, including tasks; no body falls back to the VM |
| G-138 | open | The Wizard's OS receives a core Wasm module as a `wzi build` output format whose imports map onto `TargetDriver`; the format is decided in [ADR-0199](docs/decisions/0199-two-drivers-two-budgets-one-deferred-output.md) and delivered here, once a backend emits it and the OS owner binds a Bedrock revision | G-082, G-109 | [ADR-0199](docs/decisions/0199-two-drivers-two-budgets-one-deferred-output.md) | One core module runs on the OS driver with the same output as the VM |
| G-112 | open | The production compiler and first-party tools are written in Wizzy: lexer, parser, lowering, checker, effects, formatter, package driver, diagnostics, query service, CLI, LSP, MCP, and docs; the runtime and codegen substrate may stay Rust; no mechanical transliteration | G-111 | [ADR-0127](docs/decisions/0127-self-hosting-closes-the-compiler-not-the-runtime.md) | The Wizzy compiler passes the same corpus, protocol, package, native, and component gates as stage 0. No library module of graph algorithm helpers exists until a consumer needs one, and such helpers start as plain functions ([ADR-0178](docs/decisions/0178-standard-library-gaps-are-decided-per-gap.md)); the M3 design document names how this row obtains graph domains |
| G-113 | open | The fixed point is reached and retained: Rust stage 0 builds A, A builds B, B builds C, and B and C are byte-identical after explicitly normalized metadata | G-109, G-111, G-112 | [ADR-0127](docs/decisions/0127-self-hosting-closes-the-compiler-not-the-runtime.md) | Fixed-point artifacts and logs are retained and reproducible from a clean machine with a hostile input corpus and cross-backend tests |
| G-114 | open | An auditable bootstrap seed: the last required Rust stage 0 source and toolchain, or a smaller portable seed, is frozen and documented; two feature-complete production compilers are never maintained indefinitely | G-113 | [ADR-0127](docs/decisions/0127-self-hosting-closes-the-compiler-not-the-runtime.md) | The seed is documented and rebuildable; diverse double compilation is a post-preview trust milestone, not a bootstrap requirement |

## v0.5: First public preview (M5)

The first public preview is not a finished language. It delivers these together:
installable signed and checksummed artifacts, the self-hosted compiler, the package,
authority, and interop demonstration, the backend crucible, the algorithm corpus, an
editor path, concise docs, governance, a security contact, and scoped contributor tasks.
It does not claim production stability, a broad ecosystem, complete multicore, every
theorem, or a complete OS userland. Repository visibility and the first promoted,
versioned release happen in one coordinated change; there is no dead public repository
phase ([ADR-0126](docs/decisions/0126-stability-is-earned-in-stages.md)). From this
point patch releases preserve valid source, and a breaking preview change occurs only
through a named language-level transition with a migration or a targeted error.

**Gate:** [Gate 2: public preview](docs/launch/readiness.md#gate-2-public-preview).

| ID | Status | Decision | Depends on | Record | Acceptance |
| --- | --- | --- | --- | --- | --- |
| G-115 | open | The first public preview ships as a concentrated proof, and repository visibility and the promoted release happen together | G-113, G-116, G-117 | [ADR-0126](docs/decisions/0126-stability-is-earned-in-stages.md) | Every Gate 2 artifact is bound to one candidate source SHA and nothing beyond the release contents is claimed |
| G-117 | open | Public infrastructure is boring and trustworthy: protected `main`, required CI, release signing and attestation, a vulnerability route, a license inventory, an immutable release record, backup ownership, contributor terms, templates, support boundaries | G-111 | none yet | A public contributor cannot bypass the evidence gates by accident |
| G-123 | open | Novelty claims stay conservative: Wizzy is a coherent synthesis of proven ideas and current research, and original research is claimed only after a publication-quality search, artifact, and result | G-001 | none yet | No "first" rests on a casual web search; the candidate contributions are listed as candidates |
| G-130 | open | The root story is one falsifiable thesis about designing value semantics, optimized reuse, capture-aware effects, capability security, structured concurrency, and a queryable compiler as one system; AI appears late, as a consequence of richer compiler contracts | G-001 | none yet | A technical reader explains why Wizzy exists without reciting a feature list |
| G-131 | open | The README is a gateway: thesis, one tested program, three concrete advantages, honest status, install and run, and links; no journal, status matrix, benchmark notes, CLI manual, or repeated caveats | G-008 | none yet | The README is substantially shorter and cannot drift from STATUS and this file |
| G-132 | open | The homepage and tour lead with code: hero, program, three technical differences, compiler demo, concise status, call to action; limitations in separate callouts | G-130 | none yet | Visitors meet the language before the evidence, and the evidence stays one click away |
| G-133 | open | Contributor lanes exist before the reveal: fuzzing, transactions, runtime TCB, formal arguments, package security, drivers, native bindings, components, algorithms, docs, editors | G-117 | none yet | Every starter task is bounded, names files, tests, and an exit criterion, and has a maintainer response path |
| G-139 | open | Hosted platform qualification: the host-dependent acceptance of M2 reruns on Windows and macOS, which the project can run only where hosted runners exist | G-073, G-077, G-081, G-098 | [ADR-0200](docs/decisions/0200-the-integrator-declares-m2-on-what-a-tier-runs.md) | The same package graph and the pinned standalone package without Rust (G-073), the native library loaders (G-077), the target matrix (G-081) and the runtime benchmark records (G-098) each pass on a Windows and a macOS runner at one revision, with the records retained |
| G-136 | open | A six-reader semantic-predictability study: independent experienced programmers predict calls, copies, moves, suspension, cleanup, authority, and UFCS resolution on unfamiliar snippets | G-030 | [ADR-0166](docs/decisions/0166-the-reader-study-gates-the-public-preview.md) | Six independent experienced programmers predict behavior on 16 unfamiliar snippets with fixed executable answer keys, first from source and then with normal tools; record calls, copies/moves, effects, suspension, cancellation, cleanup and transfer, confidence, reasoning and disagreements. Two independently repeated material misconceptions, or one reproducible unsafe conclusion surviving normal tooling, require a documented repair and follow-up before sign-off; prefer simpler defaults, diagnostics and hover, with semantic changes following the ADR process, or the migration law after the Foundation Baseline |
| G-137 | open | The [agent bet](docs/vision.md#the-bet) is measured: the [agent rehearsal](evals/agents/README.md)'s tasks are also written in Python, TypeScript, Go and Rust on the same hosts and models, and three areas are compared: first-run check and test results, repair turns to a green run, and authority or out-of-root violations | none | none yet | Paired records are retained outside the tree under [ADR-0174](docs/decisions/0174-evidence-lives-outside-the-tree-and-a-declaration-is-a-page-plus-a-tag.md) and reported as comparisons on named hosts and models with no pass mark ([ADR-0176](docs/decisions/0176-performance-numbers-are-information-not-doors.md)); losses are published beside wins, and no public sentence about coding agents outruns them |

## After the preview (M6)

Ordinary concurrency is tasks, values, moves, and actors
([ADR-0135](docs/decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md)):
production tasks use every core behind the same green-task model, actors are the normal
shared-service abstraction, and direct shared memory (`Shared<T>`, closure-guarded cells,
atomics) lives in an explicit expert module, **acyclic by type**: no weak references, no
cycle detector, no cycle collector, ever
([ADR-0032](docs/decisions/0032-shared-acyclic.md)). Identity that must cycle lives in an
owned graph domain with typed generational handles
([ADR-0131](docs/decisions/0131-identity-lives-in-an-owned-graph-domain.md)), whose design
is fixed before the Foundation Baseline and whose implementation is here; the laws that
design must settle, and the route by which the M4 compiler obtains an implementation, are
[decision points](#decision-points). Supervision
matures from the minimal boundary M2 ships into the operability tooling a long-running
service needs. Package-manager integrations start only after G-115 has proved the
release archives on clean machines: they install the exact checksummed, attested release
assets and never become a second build or publication path. These are committed directions,
not reasons to stay private: a blocker
named in Gate 2 pulls an item earlier, and nothing else does.

| ID | Status | Decision | Depends on | Record | Acceptance |
| --- | --- | --- | --- | --- | --- |
| G-093 | open | Multicore scheduling behind the green-task model: work stealing or equivalent, task-local data confined, migration establishing the happens-before edge, cross-thread allocation and free supported; schedule independence under multicore is a [decision point](#decision-points) | G-115 | [ADR-0135](docs/decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md) | TSan stress, scheduler model tests, fairness and latency bounds, cancellation under migration, the non-atomic RC premises, multi-platform load tests; the four obligations the model establishes are recorded before implementation in [design/concurrency.md](docs/design/concurrency.md): confinement of task-local places under migration, promotion only at actor-state and expert-cell construction, the expert module's sharing semantics, and the memory-order edge of the park, steal and resume handoff with the delayed-free allocator; T5 is re-argued on that premise under ADR-0135, with DRF-à-la-Mode as a template whose own premises are recorded beside it, and stays `specified` until then |
| G-094 | open | Actors are the normal shared-service abstraction: isolated state serialized by the runtime, colorless calls, specified mailbox bounds, backpressure, cancellation, supervision, placement, reentrancy, and shutdown | G-093, G-115 | [ADR-0135](docs/decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md) | Cache, connection manager, registry, worker pool, and actor-to-actor failure under multicore simulation and replay; the actor workload of the runtime benchmarks, moved here from G-098 |
| G-095 | open | Direct shared memory lives in an expert library: closure-guarded cells, atomics, and synchronization whose access cannot escape, with suspension while holding access rejected and a stated panic law | G-093, G-115 | [ADR-0135](docs/decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md) | Counters, a read-mostly index, a contended cache, native integration, deadlock and poison diagnostics |
| G-096 | open | The owned graph platform: `Arena<T>` with typed generational handles and a standard `Graph<Node, Edge>` layer; the arena owns storage, handles are values, relationships may cycle, stale access is checked, dropping the arena reclaims the domain | G-115 | [ADR-0131](docs/decisions/0131-identity-lives-in-an-owned-graph-domain.md) | Compiler symbol graph, cyclic workflow graph, parent and back edges, deletion and reuse, stale handles, large traversal, persistence round-trip; paired scenarios exercise the laws the M3 design fixes: a handle issued before a value-semantic copy of a domain resolves in both copies, an insertion made after the copy is distinguishable across them, an unrelated domain with a matching slot and generation is rejected, removal followed by reuse is stale, and a persistence round trip remaps handles explicitly; logical retirement of a domain and the bounded reclamation of its payloads under ADR-0140 are observed apart |
| G-097 | open | Service operability is a gate: task, scope, and supervisor dumps, cancellation ancestry, deadlock graphs, mailbox visibility, structured panic chains, redacted effect traces, COW profiler, backend attribution, shutdown diagnostics | G-090, G-093, G-094, G-115 | none yet | Operators diagnose seeded failures in the reference backend service without debug-only semantics |
| G-118 | open | Package-manager distribution follows the first public release: a project-maintained Homebrew tap, WinGet and Scoop manifests, and a Nix package install the versioned `wzi` and `wizrun` release archives; GitHub Releases remain the sole binary source of truth | G-115, G-117 | none yet | Clean macOS, Linux, and Windows machines install, upgrade, run `wzi --version`, and uninstall each supported channel; every package pins the release URL and SHA-256, and the published instructions name its support boundary |

## 1.0 (M7)

A self-hosted compiler does not establish 1.0. Wizzy 1.0 is the point where the language has
survived multiple substantial backend systems and long-running operations, package
compromise and build-system threat modeling, native and component ecosystems, multicore
tasks with actors, supervision, backpressure, and graceful shutdown, graph-heavy
applications, Wizard's OS userland work, a broad standard library and independent
packages, external users and library authors, a compatibility transition in public,
mature compiler performance and tooling, and evidence strong enough for the guarantees
actually claimed. At 1.0 a supported language edition stays accepted across future 1.x
compilers; incompatible source evolution is opt-in or major-versioned; package, bytecode,
query protocol, lockfile, component, and native ABI compatibility are versioned
separately rather than tied to source 1.0 by accident; deprecated APIs have explicit
migration paths; central safety and security claims have evidence appropriate to their
wording; and any implementation detail that preserves observable contracts may still be
replaced.

**Gate:** [Gate 3: 1.0 stability](docs/launch/readiness.md#gate-3-10-stability). No
ledger item is homed at M7: the Wizard's OS userland is built on the M2 platform seam
(G-082) and the M6 platform, and the 1.0 evidence is the accumulated acceptance of every
earlier row plus the survival list above. An M7 row is added by a record, not by
inheritance.

## Theory track (parallel to all milestones, ADR-0023 as amended by ADR-0125, sequenced by ADR-0042)

**Wizzy Core's executable relation gates M2, and no theorem gates a milestone** ([ADR-0042](docs/decisions/0042-theory-sequencing.md),
[ADR-0085](docs/decisions/0085-the-core-gate-is-an-executable-relation.md),
[docs/design/formal.md](docs/design/formal.md)). The old rule (each theorem lands before
or with its feature) is superseded, because it was unmeetable as written: a theorem is
about an artifact, and the artifact did not exist. The closed relation and executable
index now exist ([docs/formal/core.md](docs/formal/core.md)). T1 to T7 are `specified`;
nothing is `argued` or `mechanized`.

- **Gates M2: Wizzy Core executable relation (held)**
  ([docs/formal/core.md](docs/formal/core.md)).
  Syntax, typing with capture-set effects, call-by-value-result for `inout`, exclusivity,
  linearity for resources, a fuel-metered concurrent semantics, marks, and the mode
  vocabulary, covering what has *shipped*. No proof assistant was required
- **Then, in track order, gating nothing**: proofs of T1 type soundness, T2
  authority/capture soundness, T3/T4 value semantics and exclusivity, T5 race freedom,
  T6 production preemption, and T7 scope/termination quiescence. All six rows are
  `specified`; none is `argued` or `mechanized`. G-121 fixes the order in which they rise
- **Every guarantee names its evidence class where it is claimed**: `implemented`,
  `tested`, `specified`, `argued`, `mechanized`, or `assumed`, with `cited` marking an
  imported result; the closed vocabulary lives in
  [docs/design/formal.md](docs/design/formal.md)
  ([ADR-0125](docs/decisions/0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md)
  amending ADR-0042 §3). This is the check that replaces the release gate: it
  fires on every sentence rather than once a version, and `mechanized` can be verified
  against the repository in one command
- **Fuel scheduling**: the production FIFO bound is `specified` as T6; a proof and broader
  latency/starvation analysis remain unwritten
- **M2**: manifest-soundness theorem (derived capability categories are conservative
  over-approximations; capture tracking graduates scopes)
- Imported, not re-proven: Perceus garbage-freedom, drop-guided reuse, TRMC (the Koka
  line's published proofs cover the algorithms we specified)

Six more joined on 2026-08-24, when the last sixteen open forks were decided
([ADRs 0026 to 0037](docs/decisions/README.md)). Each looks like a first: the
published prior art stops one step short, or no prior art was found. None gates a
release; one is deliberately a race.

**Provenance, stated once for the whole table.** The absences below were established by a
web-research pass on 2026-08-23/24, not by a human search of the venues that would carry
the work. A keyword pass is good at finding prior art and poor at proving its absence, so
each row reads *no treatment was found*, not *none exists*, and the claims share a fate,
since one refutation costs the reader confidence in the other five. Any row promoted to
an unqualified first carries the search that justifies it, and G-123 keeps the promotion
conservative.

A second pass on 2026-09-03 found treatment for two of them and narrowed both rows to what
is actually open ([alignment-2026-09-03.md](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/alignment-2026-09-03.md)). An
absence claim can stop being true, and this table records each time one does.

| Theorem | Why it is open | Decided in |
| --- | --- | --- |
| **Information-flow theorem** over the labeled-value core | authority capture is separate from value/PC labels; the theorem remains track work and is not yet `specified` | [ADR-0084](docs/decisions/0084-information-flow-is-not-authority.md) |
| **Totality**: marking succeeds on every parse tree, effect rows included | the recipe is `mechanized` for types elsewhere (Hazel, POPL 2024) and imported here as `cited`. Gradual *effects* are older than that (A Theory of Gradual Effect Systems, ICFP 2014; JFP 26, 2016), so what is open is not gradualizing effects but marking them **totally**: no parse tree left meaningless | [ADR-0029](docs/decisions/0029-marked-core.md) |
| **Incremental ≡ batch** for the query spine, marks included | from-scratch consistency is proved for an incremental calculus (Incremental Computation with Names, OOPSLA 2015), so the theorem class is settled. What is open is the same property over a *marked* core, where the incremental result must agree with the batch result about the marks too | [ADR-0029](docs/decisions/0029-marked-core.md) |
| **Nursery semantics**: quiescence, error groups, shielded cleanup | no formalization of Trio-style nursery semantics was found; rechecked 2026-09-06 with the same result ([reset record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/documentation-reset-2026-09-06.md#research-recheck)) | [ADR-0031](docs/decisions/0031-liveness.md) |
| **Acyclicity**: `Data` holding transitively at every identity-owned payload ⇒ every heap is a DAG ⇒ RC is complete | the load-bearing lemma under the no-GC identity, now closed at every identity-owned payload by `Data`; `Transfer` keeps it, because a move has one owner ([ADR-0132](docs/decisions/0132-a-resource-may-move-between-tasks-atomically.md)) | [ADR-0032](docs/decisions/0032-shared-acyclic.md), [ADR-0071](docs/decisions/0071-identity-payloads-require-data.md) |
| **Simulation adequacy**: the test scheduler explores real schedules | no `mechanized` link between a simulator and a real runtime was found | [ADR-0030](docs/decisions/0030-deterministic-simulation.md) |

## Decision points

Choices the program defers on purpose, each with the event that decides it and the record
that owns it. A row here is not open law: the owning record already fixed the mechanism,
and only the named remainder waits for the evidence that decides it. Nothing above M2 is
decided early, and nothing below it stays open.

| Decision | Decided when | Owner | Candidates on file |
| --- | --- | --- | --- |
| Any collision the six accepted bit operators cause | Closed at M1: the grammar validation found none (`bit_operators_parse_beside_generic_closers_and_inout_markers`) | [ADR-0134](docs/decisions/0134-systems-numerics-and-bytes-are-ordinary-types.md) | None needed |
| Lockfile, policy-file and registry-protocol names | Closed at M2 by [ADR-0189](docs/decisions/0189-a-package-is-a-directory-resolved-by-minimal-version-selection.md) and [ADR-0190](docs/decisions/0190-the-install-diff-has-six-facts-three-dispositions-and-one-hard-line.md): `wzi.lock`, a `[policy]` table in the root `wzi.toml`, and the directory protocol `wizzy.registry-v1` | [ADR-0189](docs/decisions/0189-a-package-is-a-directory-resolved-by-minimal-version-selection.md), [ADR-0190](docs/decisions/0190-the-install-diff-has-six-facts-three-dispositions-and-one-hard-line.md) | None needed |
| The graph-domain handle and method surface, and the laws the design must settle: cross-domain handle identity, handle validity across value-semantic copies of a domain, divergent insertions into copied domains, generation exhaustion and wraparound, stale lookup, nested updates, callbacks and suspension inside a scoped update, interior-reference escape, node-payload ownership and the resources a payload may hold, logical retirement versus reclamation work, deferred destruction and accounting, serialization with explicit remapping, task transfer and sharing, and the native and component boundaries; and whether a call may yield a scoped place, as one mechanism for `Map` and `Arena` ([ADR-0178](docs/decisions/0178-standard-library-gaps-are-decided-per-gap.md)), which has no row until this design decides it | The M3 design document, before the baseline, with the paired scenarios of G-096 as its worked examples; a random or global identity mechanism that contradicts purity, determinism or serialization is not a candidate, and a meaning other than [ADR-0131](docs/decisions/0131-identity-lives-in-an-owned-graph-domain.md)'s one-step retirement needs a superseding record | [ADR-0131](docs/decisions/0131-identity-lives-in-an-owned-graph-domain.md), [ADR-0140](docs/decisions/0140-teardown-retires-through-bounded-synthetic-turns.md) | Fixed by that document; the review's questions are kept in the [frontier integration record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/frontier-review-integration-2026-09-07.md). Inputs from the 2026-11 language survey: a domain's handles are already slot positions within it, so its byte image can be written whole and read back only through a pass that verifies every handle, as [Goose](https://github.com/aardappel/goose/blob/master/docs/goose_spec.md) does with pool-relative references and `from_bytes`; Vale's successor dropped generational references to arbitrary objects in 2026 ([Valen](https://verdagon.dev/blog/golden-spike-reviving-vale-valen)), which does not reach generations on handles into an owned arena; and one declaration with `let`, `inout`, `sink` and `set` variants chosen by use as the scoped place ([Hylo subscripts](https://docs.hylo-lang.org/language-tour/subscripts)) |
| How the self-hosted compiler of M4 obtains graph domains that are implemented at M6 | The same M3 design document names the route; no temporary API is invented and no M6 work moves silently | [ADR-0127](docs/decisions/0127-self-hosting-closes-the-compiler-not-the-runtime.md), [ADR-0131](docs/decisions/0131-identity-lives-in-an-owned-graph-domain.md); G-096, G-112 | A compatible early implementation of the fixed design pulled forward under the Gate 2 blocker rule of the [identity register](docs/vision.md#identity-register); an ordinary index-keyed representation as the supported bootstrap representation, adopting `Arena<T>` after M6; or no dependency on graph domains until after M6 |
| Whether inferred borrowing across helper calls and closure-set specialization join the WIR-M pass set | When the bounded experiments E-5 and E-6 report their success or stop criteria under the [revised evaluation criteria of 2026-09-07](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/frontier-review-integration-2026-09-07.md#revision-of-the-evaluation-criteria-2026-09-07), which supersede the first proposals' measurement fields, with their 1.5x clause retired by [ADR-0176](docs/decisions/0176-performance-numbers-are-information-not-doors.md), beside a fresh memory comparison on one machine and against the G-023 pass contracts | [ADR-0010](docs/decisions/0010-memory-optimized-rc.md), [ADR-0086](docs/decisions/0086-native-execution-holds-the-performance-gate.md), [ADR-0107](docs/decisions/0107-native-optimization-follows-pointwise-proofs-and-ownership.md); G-023 | The current liveness pass with reference-counting fallback stays; E-5 admits acyclic read-only list and aggregate computations with helper calls; E-6 admits callback-heavy programs under compile-work and code-size controls; neither rejects an accepted program or adds a public annotation |
| Whether values whose lifetimes nest lexically leave reference counting for compiler-assigned bump regions | G-108's record, informed before the baseline by bounded experiment E-7: an engine-only prototype of these candidates and of the inline layout below on the native tier, with no syntax and no change to the VM's semantics, reporting a memory and time comparison on a named machine under [ADR-0176](docs/decisions/0176-performance-numbers-are-information-not-doors.md); it stops when a candidate needs an annotation, rejects an accepted program, or changes output, panic text or cleanup order | [ADR-0010](docs/decisions/0010-memory-optimized-rc.md), [ADR-0180](docs/decisions/0180-two-engines-with-separate-jobs.md); G-108 | Data stacks the compiler counts and assigns, each freed in one store at scope exit with at most one growable value on top, as in [Goose](https://github.com/aardappel/goose), which reports beating safe Rust with no lifetime syntax in a language without a general heap; whole-program escape analysis after inlining that moves values which do not escape to the stack, as in [Inko 0.20](https://inko-lang.org/news/inko-0-20-0-reducing-heap-allocations-by-50/), which reports about half of heap values moved; or neither. No candidate adds a public annotation, rejects an accepted program, or changes output, panic text or cleanup order |
| How far value layout goes past one block per aggregate | G-108's record, informed by E-7 | [ADR-0180](docs/decisions/0180-two-engines-with-separate-jobs.md); G-029, G-108 | Variable-size inline payloads, where an enum takes its variant's size and nested text and lists sit inline with no internal pointer, as in [Goose](https://github.com/aardappel/goose/blob/master/docs/goose_spec.md); or one block per aggregate as G-108 states. Either way G-029's cost model and `wzi explain-memory` show which layout a value gets, because readers must still predict where copies happen |
| Whether the verification dial reports a verdict per clause, and whether an opt-in proving notch returns | The record that brings refinement and contract checking back from [Roadmap subtraction](#roadmap-subtraction) | [ADR-0036](docs/decisions/0036-verification-dial.md) | A query that answers, for every `requires`, `ensures` and `where` clause, whether it was discharged statically, is checked at run time, or lies outside the decidable fragment, as [Vera](https://github.com/aallan/vera) reports its tiers; an off-by-default `wzi prove` over quantifier-free obligations, where a tool proposes invariants and the prover checks them, as in [MoonBit 0.9](https://www.moonbitlang.com/blog/moonbit-0-9-release) and Lean's `mvcgen`. The default build stays solver-free and quantifiers stay out either way |
| The language-level manifest and compatibility modes | G-116 at M3 | [ADR-0126](docs/decisions/0126-stability-is-earned-in-stages.md) | Fixed by the six migration laws |
| Whether a program can ask for schedule independence under multicore, and how | M6's design, with G-093 | [ADR-0182](docs/decisions/0182-scope-deterministic-leaves-the-language.md) | Tasks with no channels and no nondeterministic effect; Kahn's one-sender, one-receiver rule from channel ends owned as resources; both unbuilt and unproved |
| Actor mailbox bounds, backpressure, placement and shutdown, and what memory an actor owns | The M6 record that makes the first actor compile | [ADR-0135](docs/decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md) | One heap with ownership-checked transfer, or a heap or graph domain per actor that is freed in one step and carries its own quota; a send that moves a `Transfer` value without copying it; mailboxes bounded by default, with `send` returning an admission result |
| Whether hot upgrade is in scope for long-lived services | Before the M6 record that makes the first actor compile, so the actor and module design does not rule it out by accident | [ADR-0135](docs/decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md) | Generation rollout: start a new generation, move traffic and handles to it, drain and retire the old one; or out of scope, said by that record |
| How a parked task waits on a socket, and how the target driver reports readiness or completion while the simulation driver still replays it | Closed at M2 by [ADR-0185](docs/decisions/0185-a-host-wait-is-a-completion-the-driver-reports.md), decided at M2-S2 for pipes and timers before the first listener: the driver reports completions once per scheduler turn, with an abandon rule for an in-flight operation | [ADR-0185](docs/decisions/0185-a-host-wait-is-a-completion-the-driver-reports.md) | None needed |
| Whether one process hosts mutually untrusted code, or the OS process boundary does | Closed at M2 by the G-072 threat model's declaration: mutually untrusted code is separated by the OS process boundary, and in-process tenancy is unsupported in M2 | [ADR-0129](docs/decisions/0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md) | None needed |
| Restart strategies: whether one-for-one and one-for-all restart belong to the language, the standard library, or neither | Closed at M2 by [ADR-0198](docs/decisions/0198-a-supervised-body-is-a-task-and-its-fault-is-a-value.md): neither; one `supervise` around a `scope` is one-for-all and one per child is one-for-one, and an incarnation is a fresh task no stale handle can reach | [ADR-0198](docs/decisions/0198-a-supervised-body-is-a-task-and-its-fault-is-a-value.md) | None needed |
| How reference counts and park, wake, cancel and shielded cleanup stay sound on several workers | M6's design, with G-093 | [ADR-0135](docs/decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md) | A value that turns atomic when it first crosses a worker, its cost shown by `wzi explain-memory`; a model-checked specification of the scheduler protocol beside the simulation driver, with a broken variant that must produce a counterexample |
| What the runtime asks of Bedrock under multicore and on the OS driver | G-082's driver record, with G-093 | [ADR-0128](docs/decisions/0128-there-are-two-foreign-boundaries.md) | Placement and preemption hints, a low-latency scheduling class, per-process handle tables with rights, ring I/O with cancel or abandon, timer wakeups, and a write-then-seal code primitive only if native code is generated on the OS |
| Whether service benchmarks report tail latency | The first long-running service benchmark, at G-094's acceptance | [ADR-0176](docs/decisions/0176-performance-numbers-are-information-not-doors.md) | p99 and p99.9 per request beside throughput, reported as information |
| Whether `wzi run` uses native code the way `go run` does | Once native compilation is fast and cached, after G-109; a direction, not a commitment | [ADR-0180](docs/decisions/0180-two-engines-with-separate-jobs.md) | Keep the VM; compile and cache behind `wzi run` |
| Diverse double compilation | After the first public preview | G-114, [ADR-0127](docs/decisions/0127-self-hosting-closes-the-compiler-not-the-runtime.md) | None needed before then |
| The governance model | 1.0 | [GOVERNANCE.md](GOVERNANCE.md) | Reaffirm or replace |

## Roadmap subtraction

The subtraction rubric in [docs/vision.md](docs/vision.md#feature-subtraction-rubric),
derived from the planning document, replaces the old non-goals list: a feature is active, committed,
deferred, or refused, and every proposal is scored before it enters a table above
([CONTRIBUTING.md](CONTRIBUTING.md), [GOVERNANCE.md](GOVERNANCE.md)). A deferred
item is not refused: it re-enters through a record and an accepted program. A refused
item re-enters only when identity-level evidence changes, which the identity register in
[docs/vision.md](docs/vision.md) names per choice.

**Active before the Foundation Baseline (M1 and M2)**

- the final six ergonomic changes (G-040 to G-045, G-055)
- explicit user interfaces (G-046, G-057)
- systems numerics and `Bytes` (G-048 to G-050)
- stored-function effect rows (G-047)
- `Transfer` and value-semantic sends (G-051, G-052, G-092)
- the compiler stack and transaction repairs (G-020, G-021)
- the prefix-typability query (G-031)
- the minimal supervised fault boundary (G-090)
- fuzzing, TCB hardening, resource budgets, and semantic oracles (G-023 to G-026)
- runtime attenuation and scoped capabilities (G-070 to G-072)
- reproducible packages and sandboxed build plugins (G-073 to G-076)
- the native C ABI and Wasm components (G-077 to G-079)
- the reference package, backend, algorithm, and compiler crucibles (G-110)
- the remaining small library gaps (G-083)

**Active before the first public preview (M3 to M5)**

- the Foundation Baseline and the language-level machinery (G-111, G-116)
- the production self-hosted compiler and tooling (G-112)
- the A builds B builds C fixed point (G-113)
- installable release artifacts (G-115, G-117)
- concise public docs and governance (G-130 to G-133)
- the agent-authoring comparison (G-137)
- hosted Windows and macOS qualification of the M2 host clauses (G-139)

**Committed after the preview unless a blocker pulls one earlier (M6 and M7)**

- full multicore work stealing (G-093)
- mature actors and actor operability (G-094, G-097)
- the expert shared-memory and atomic library (G-095)
- the complete graph and arena platform (G-096)
- the Wizard's OS userland runtime and application suite (G-082)
- the broad service performance matrix (G-098)
- diverse bootstrap trust (G-114)
- package-manager distribution after the first public release (G-118)

**Deferred from active scope**

- tagged strings (`sql"..."`, `html"..."`) ([ADR-0064](docs/decisions/0064-tag-protocol-deferred.md)):
  the feature stands and the guarantee is
  decided, but ADR-0064 struck the protocol a tag receives and recorded no replacement,
  and the shape that can carry a typed value needs the explicit interfaces of
  [ADR-0133](docs/decisions/0133-an-interface-is-conformed-to-explicitly.md) to exist
  first. The lexical form is **not** reserved, and does not need to be: `sql"..."` is
  refused today as an unknown name beside a string, and giving a rejected form meaning
  later takes nothing from anyone
  ([ADR-0122](docs/decisions/0122-the-freeze-covers-what-compiles.md),
  [sketch](examples/future/tagged_strings.wzi))
- partial execution around typed holes ([ADR-0029](docs/decisions/0029-marked-core.md))
- broad metaprogramming, with typed derives first if it returns
  ([ADR-0024](docs/decisions/0024-derived-traits.md))
- automatic parallelism ([ADR-0031](docs/decisions/0031-liveness.md))
- broad refinement and contract solver work, including the e-graph notch of
  [ADR-0036](docs/decisions/0036-verification-dial.md)
- the full information-flow language
  ([ADR-0084](docs/decisions/0084-information-flow-is-not-authority.md))
- large outer-library expansion not needed by a crucible
  ([ADR-0028](docs/decisions/0028-stdlib-scope.md))
- additional protocol and client integrations beyond one excellent reference path
  ([ADR-0110](docs/decisions/0110-tool-protocol-state-and-query-schemas-are-one-contract.md))
- marketplace and editor proliferation
  ([ADR-0126](docs/decisions/0126-stability-is-earned-in-stages.md))

**Refused unless identity-level evidence changes**

- a global cycle collector for ordinary Wizzy values
  ([ADR-0131](docs/decisions/0131-identity-lives-in-an-owned-graph-domain.md))
- public lifetime, ownership or memory annotations in ordinary source, and a second
  ordinary ownership model beside value semantics
  ([ADR-0003](docs/decisions/0003-value-semantics-inout.md),
  [ADR-0010](docs/decisions/0010-memory-optimized-rc.md),
  [ADR-0131](docs/decisions/0131-identity-lives-in-an-owned-graph-domain.md))
- delimited-continuation effect handlers in place of capability values
  ([ADR-0018](docs/decisions/0018-research-pass-refinements.md))
- general `async`/`await` coloring
  ([ADR-0005](docs/decisions/0005-colorless-concurrency.md))
- source-level `nosuspend`
  ([ADR-0078](docs/decisions/0078-contracts-use-clauses-not-closed-syntax.md))
- component-only interop
  ([ADR-0128](docs/decisions/0128-there-are-two-foreign-boundaries.md))
- ordinary unrestricted native pointer programming
  ([ADR-0128](docs/decisions/0128-there-are-two-foreign-boundaries.md))
- arbitrary hidden package lifecycle scripts
  ([ADR-0129](docs/decisions/0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md))
- default permission prompts for normal conventional-host execution
  ([ADR-0129](docs/decisions/0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md))
- structural conformance determined by whichever functions happen to be in scope
  ([ADR-0133](docs/decisions/0133-an-interface-is-conformed-to-explicitly.md))
- silent semantic reinterpretation
  ([ADR-0126](docs/decisions/0126-stability-is-earned-in-stages.md))
- marketing planned features as shipped
  ([ADR-0125](docs/decisions/0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md))
- model calls as language primitives: a model provider is a host service reached through a
  capability and a library, like any other ([vision non-goals](docs/vision.md#non-goals))
- a hole that a model fills while the program runs: a typed hole is checked and traps when
  reached ([ADR-0029](docs/decisions/0029-marked-core.md))
- optional or gradual typing, and positional or nameless bindings in place of names
  ([vision goals](docs/vision.md#goals))
- maintaining two complete production compilers forever
  ([ADR-0127](docs/decisions/0127-self-hosting-closes-the-compiler-not-the-runtime.md))

The surviving non-goals are unchanged from the vision: not a C replacement for kernels;
no dependent types, quantifiers, or proof authoring, since
[ADR-0036](docs/decisions/0036-verification-dial.md) draws the line at decidable
quantifier-free refinements and everything past it stays out; no mandatory AI anywhere
in the toolchain, so an LLM is never required to parse, compile, or run Wizzy.
Determinism is a *scoped goal*: reproducible builds remain an M4 gate, while the current
scheduler is reproducible under controlled inputs. Runtime behavior may vary through
declared host effects (including I/O, filesystem, environment, time, randomness, network,
and host behavior) and through concurrency.
