# Wizzy Roadmap

Sequencing rule: **design from programs inward.** Each milestone ships the spec and
examples first, implementation second, and no later milestone is declared held until its
gate is met. Nothing on this roadmap silently overrides an accepted decision: records live
in [docs/decisions/](docs/decisions/), revisiting one requires new evidence and a
superseding or amending record.
[STATUS.md](STATUS.md) states what Wizzy does today; this file owns what comes next.

Start with the [program map](#program-map), then the
[Foundation work](#v03-foundation-m0-to-m3) and its acceptance rows. The
[decision points](#decision-points) identify deferred choices.

## Program map

Wizzy makes concurrent systems programs as easy to reason about as their
sequential parts. A reader can tell which values change, what a
dependency may do and what survives cancellation, and the compiler answers
those same questions for an editor or a coding assistant. Judge the result on
ordinary hosts by correctness, readability and the measured cost of the guarantees.

The program is dependency-ordered. Later work may prototype early, but no milestone is
declared held out of order. Versions name gates: `v0.3` is the version whose
exit is the Foundation and Bootstrap Baseline. Every item of the first planning ledger has exactly one row in the milestone
tables below; its owner decisions are D01 to D18, and D17 is the six ergonomic forms of
[ADR-0136](docs/decisions/0136-six-ergonomic-changes-close-the-syntax-faucet.md).
[GOVERNANCE.md](GOVERNANCE.md) says how a row is added, moved, or removed.

| Milestone | Version | Scope | Gate |
| --- | --- | --- | --- |
| M0 | v0.3 | Law reconciliation: [ADR-0125](docs/decisions/0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md) to [ADR-0136](docs/decisions/0136-six-ergonomic-changes-close-the-syntax-faucet.md), this map, and the milestone tables | The M0 slice green: records, index, staged thesis and status, and the program tests; held at `57a1d77` ([declaration](docs/declarations/m0.md)) |
| M1 | v0.3 | G-020 and G-021 open the compiler repairs; after G-020 through G-028 hold, explicit interfaces lead the corpus-driven batch of D17's six forms, systems numerics and `Bytes`, stored-function effect rows, and `Transfer` | The M1 delivery stages qualify current execution paths; all non-standing M1 rows hold, and later boundary stages remain explicit; held at `80cf76c` ([declaration](docs/declarations/m1.md)) |
| M2 | v0.3 | Attenuation, host modes, packages, sandboxed build plugins, the native C ABI, Wasm components, and the minimal supervised fault boundary | The G-072 threat model at entry; at exit, a sandboxed third-party package installed, capability-audited, and run with attenuated authority end to end; held at `6af4707` on the Linux reference host ([declaration](docs/declarations/m2.md)) |
| M3 | v0.3 exit | The Foundation and Bootstrap Baseline: a declared internal language level and its immutable gate record | [Gate 1](docs/launch/readiness.md#gate-1-foundation-and-bootstrap-baseline) |
| M4 | v0.4 | Value layout and ahead-of-time native, the self-hosted compiler, and the A builds B builds C fixed point | B and C byte-identical after normalized metadata, reproducible from a clean machine |
| M5 | v0.5 | The first public preview and the first promoted release | [Gate 2](docs/launch/readiness.md#gate-2-public-preview) |
| M6 | after the preview | Multicore, supervision maturity, actors, expert shared memory, graph domains, and package-manager distribution | Each M6 row's acceptance under multicore simulation and replay, or its stated clean-machine distribution check |
| M7 | 1.0 | The Wizard's OS userland and the 1.0 evidence | [Gate 3](docs/launch/readiness.md#gate-3-10-stability) |

Rows in the milestone tables read: **Status** as `held` or `open`, **Decision** in one
line, **Depends on** as the ledger ids that must hold before the row starts and, marked
`(hold)`, those that must also hold before it is declared held, **Record** as the accepted
decision that carries the item or `none yet` where the item is engineering under existing
law, and **Acceptance** as the condensed test. The G-020 and G-021 records are written in
their own slices.

A row is `held` when its acceptance is met and its Acceptance links the declaration page, whose
record binds the revision and the limitations; every other row is `open`. The integrator
holds a row on retained evidence
([ADR-0218](docs/decisions/0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md)).
There is no third value. Blocked is not a status but a reading of two columns: a row is
ready when it is `open` and every unmarked dependency is `held`, and blocked when it is
`open` and one is not. A row may be declared `held` only when every dependency, marked or
not, is `held`
([ADR-0149](docs/decisions/0149-a-row-starts-on-its-design-and-holds-on-its-evidence.md)).
Sub-row granularity belongs to a
delivery-stage table, not to a status. So what can start now is computed, not narrated,
and [docs/lanes.md](docs/lanes.md) assigns those rows to lanes owning disjoint paths.

## v0.3: Foundation (M0 to M3)

v0.3 is four milestones: the law is reconciled (M0), the compiler is repaired and the final
pre-baseline surface lands (M1), the authority, package, and interop vertical slice is
built (M2), and the baseline is declared (M3). What is not in a table below is in
[Roadmap subtraction](#roadmap-subtraction).

### M0: Law reconciliation

Held at `57a1d77` ([declaration](docs/declarations/m0.md)).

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

Held at `80cf76c` ([declaration](docs/declarations/m1.md)), declared by the release delegate of
[ADR-0167](docs/decisions/0167-the-integrator-declares-m1-rows-as-release-delegate.md); the
owner may reopen it. The standing rows G-029, G-092, G-110 and G-120 stay `open` with their
M1 stages qualified and their later stages in the
[table below](#later-stages-of-m1-obligations). The
[LeetCode comparison suite](evals/leetcode/README.md) is G-110's algorithm crucible and a
Gate 1 box ([ADR-0213](docs/decisions/0213-ten-corrections-close-the-m3-records-audit.md)).

| ID | Status | Decision | Depends on | Record | Acceptance |
| --- | --- | --- | --- | --- | --- |
| G-020 | held | Public `wizc` APIs run on the caller's ordinary thread stack; `on_big_stack` and its duplicates go | G-001, G-002, G-003, G-004, G-005, G-006, G-007, G-008 | none yet | Held at `57a1d77` ([declaration](docs/declarations/m0.md)) |
| G-021 | held | One inference transaction owns every speculative checker mutation; transactions nest and nothing mutates outside them | G-001, G-002, G-003, G-004, G-005, G-006, G-007, G-008 | none yet | Held at `57a1d77` ([declaration](docs/declarations/m0.md)) |
| G-022 | held | Checker modules are split by state ownership after G-021: probing, patterns, exclusivity, marks, hole fits, and existing trait obligations; G-046 adds user-declared interface obligations | G-021 | none yet | Held at `57a1d77` ([declaration](docs/declarations/m0.md)) |
| G-023 | held | Independent semantic oracles stand beside the backend differential: metamorphic tests, a small-step Core reference, per-pass WIR invariants, translation validation for native regions | G-021 | [implemented and tested continuation ownership correction](docs/decisions/0152-inserted-instructions-use-continuation-ownership.md) | Held at `80cf76c` ([declaration](docs/declarations/m1.md)) |
| G-024 | held | Compiler resource exhaustion is a designed failure: hostile source yields bounded diagnostics, never an abort, hang, or allocation explosion, and long-lived compiler and editor state stays bounded across repeated operations, discarded candidates and cancellation | G-020 | [ADR-0143](docs/decisions/0143-the-compiler-owns-its-incremental-state.md), [ADR-0177](docs/decisions/0177-three-kinds-of-compiler-limit.md) | Held at `80cf76c` ([declaration](docs/declarations/m1.md)) |
| G-025 | held | Fuzzing is a permanent matrix over lexer, parser, formatter, lowering, checker, rollback, linearity, effects, packages, bytecode, backends, capability scopes, bindings, and migrations | G-020, G-021 | none yet | Held at `d44141f` ([declaration](docs/declarations/m1.md)); migrations, capability scopes and binding clauses are seeded, shrinking generators in `crates/wizc/tests/differential.rs` since 2026-12-12 ([fuzz/README.md](fuzz/README.md)) |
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

M1-S1 to M1-S8 are in the [declaration](docs/declarations/m1.md)'s record.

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
| `G-110` permanent crucibles | Algorithms, the compiler (the Wizzy-written compiler in `compiler/`) and executable backend artifact program | M2-S5: actual package and interop application; M4: production self-hosting and fixed point; all four continue judging later features |
| `G-120` Core | Every M1 lowered construct before accepted-corpus admission | G-070 attenuation, G-077/G-078 foreign evidence, G-090 supervision, G-094 actors and G-096 graph handles; each adds rules and corpus coverage before it ships |

### M2: Authority, package, and interop vertical slice

Held at `6af4707` on the Linux reference host ([declaration](docs/declarations/m2.md)),
declared by the release delegate of
[ADR-0200](docs/decisions/0200-the-integrator-declares-m2-on-what-a-tier-runs.md). Its
exit was a sandboxed third-party package installed, capability-audited, and run with
attenuated authority end to end; the Windows and macOS runs are G-139.

**Downstream test surfaces:** three planned applications are future application
tests for the G-110 backend and package/interop crucibles. Their requirements can supply
bounded standalone language fixtures.

| Application | When it becomes a useful test surface | What it exercises |
| --- | --- | --- |
| A job runner | Once these coexist in one pinned revision: scoped processes and filesystem operations (M2-S2), secrets and HMAC (M2-S3), TCP (M2-S4), and the host/data semantics of G-081. Its first transport is TCP; HTTP and SQLite are not prerequisites. | Exact argv, cwd, and replacement environment; owned children and cancellation; live pipes and JSON/NDJSON framing; authenticated private IPC; durable append, flush, locks, and atomic replacement; deadlines, restart reconciliation, process identity, and path containment. Queue leases and job policy remain application code. |
| A review service | Once these coexist in one pinned revision: process ownership and TCP, ordinary-Wizzy HTTP and JSON/NDJSON (G-070/G-081), byte hashing (G-134), and a standalone package that runs on clean Windows without Rust (G-073). | Bounded HTTP requests and responses, split UTF-8 and malformed NDJSON, CLI/HTTP parity, process cancellation and descendants, durable event recovery, and file containment. As G-090 lands, request failure injection also exercises supervision. Review policy, vendor workflows, and replay rules remain application code. |
| A repository-standards checker | After the full M2 authority, package, and interop exit gate plus outbound HTTP. Its record codec comes before its providers and workflows. | Deterministic versioned JSON and retained provenance; concurrent provider deadlines, bounded retries, rate limits, and malformed or application-error HTTP responses; narrowed provider authority and secrets that redact and cannot serialize. Locked dependencies and attributable authority diffs exercise G-073/G-074; evidence, verdicts, and repository standards remain application code. |

Their requirements map onto existing rows and preserve the trusted-core and ordinary-library
split. These applications add no fifth crucible and no application-specific builtins. Ink owns
bounded standalone language fixtures and the owner writes the applications; no external result is
an Ink prerequisite, and naming a test surface opens no gate.

#### M2 delivery stages

M2-S1 to M2-S4 are in the [declaration](docs/declarations/m2.md)'s record; the joint witness,
which Gate 1 names, was:

| Stage | Delivers | Owning row | Requires | Held when |
| --- | --- | --- | --- | --- |
| M2-S5 | The joint integration witness: the end-to-end attenuation program, in which a third-party package receives a deliberately narrowed capability, stores a callback that captures it, runs under a scope in open mode and again in restricted mode, performs the operations the grant permits, is refused outside it (FD-11), keeps every capability and resource with exactly one cleanup owner through cancellation and cleanup, never inherits authority its caller holds but did not hand it, and names per operation whether a language check, host enforcement, component isolation, trusted native code or an unsupported boundary stops it; the preview service minting and verifying its session token through `std.secrets` and nothing else, inside a supervised domain; the package and interop crucible of G-110 with real dependencies, a sandboxed plugin, a native C-ABI library, a Wasm component and locked provenance; and the promotion of the capabilities sketch into the running corpus under ADR-0039 | The M2 gate | M2-S4, G-071, G-073, G-074, G-075, G-076, G-077, G-078, G-079, G-090 | The M2 exit gate; it holds no row by itself |

| ID | Status | Decision | Depends on | Record | Acceptance |
| --- | --- | --- | --- | --- | --- |
| G-070 | held | Capability-taking standard-library primitives and ordinary attenuation from the root `Caps` over filesystem, network, environment, clocks, randomness, processes, and target handles | G-072 | [ADR-0009](docs/decisions/0009-layered-authority.md), [ADR-0184](docs/decisions/0184-a-capability-is-a-value-its-minting-module-narrows.md), [ADR-0185](docs/decisions/0185-a-host-wait-is-a-completion-the-driver-reports.md), [ADR-0186](docs/decisions/0186-a-child-process-runs-with-host-authority-and-the-launch-says-so.md), [ADR-0188](docs/decisions/0188-net-is-a-namespace-admitted-at-the-resolved-endpoint.md) | Held at `6af4707` ([declaration](docs/declarations/m2.md)) |
| G-071 | held | Three conventional-host modes: open by default, audit, and restricted; no prompt for ordinary `wzi run`; CI never prompts; Wizard's OS may have no open mode | G-072 | [ADR-0129](docs/decisions/0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md), [ADR-0187](docs/decisions/0187-host-modes-are-launch-flags-and-an-audit-is-a-run-report.md) | Held at `6af4707` ([declaration](docs/declarations/m2.md)) |
| G-072 | held | A capability-runtime threat model is completed before attenuation lands: confused deputies, over-delegation, closure capture, revocation, path and symlink races, DNS rebinding, serialization, transfer, component imports, native escape, cleanup after cancellation | G-047 (hold), G-051 (hold) | [threat model](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/capability-runtime-threat-model-2026-10-07.md) and [paired fixture contracts](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/capability-runtime-adversarial-fixtures-2026-10-07.md); current controls tested, future boundaries specified | Held at `4d1e997` ([declaration](docs/declarations/m2.md)) |
| G-073 | held | A reproducible package model: manifest, deterministic resolver, exact lock graph, source identity, feature and target resolution, yanks, ownership transfer, offline mode, path dependencies, confusion defense, cache identity | G-072 | [ADR-0189](docs/decisions/0189-a-package-is-a-directory-resolved-by-minimal-version-selection.md) | Held at `6af4707` ([declaration](docs/declarations/m2.md)) |
| G-074 | held | Package and authority diffs inform without forcing open-mode approval; runtime expansion warns by default and policy may deny; code that runs during build needs explicit recorded trust | G-053, G-072, G-073 (hold) | [ADR-0129](docs/decisions/0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md), [ADR-0190](docs/decisions/0190-the-install-diff-has-six-facts-three-dispositions-and-one-hard-line.md) | Held at `6af4707` ([declaration](docs/declarations/m2.md)) |
| G-075 | held | Build plugins declare inputs, outputs, environment, tools, network, native compiler access, and determinism class, and run in a capability-restricted sandbox; no lifecycle shell scripts | G-072, G-073 (hold), G-077 (hold) | [ADR-0129](docs/decisions/0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md), [ADR-0191](docs/decisions/0191-a-build-plugin-is-a-wizzy-program-with-a-declared-sandbox.md) | Held at `6af4707` ([declaration](docs/declarations/m2.md)) |
| G-076 | held | Package security beyond authority deltas: checksums, signatures, provenance, compromise response, typosquatting, namespace transfer, mirrors, and malicious updates whose authority set does not change | G-072, G-073 (hold) | [ADR-0129](docs/decisions/0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md), [ADR-0192](docs/decisions/0192-package-integrity-is-identity-signature-and-drill.md) | Held at `6af4707` ([declaration](docs/declarations/m2.md)) |
| G-077 | held | A generated, trusted native C-ABI boundary from a declarative binding contract covering convention, layout, ownership, transfer, borrow duration, bounds, nullability, callbacks, blocking, affinity, errors, cleanup, and trust class | G-048, G-049, G-072 | [ADR-0128](docs/decisions/0128-there-are-two-foreign-boundaries.md), [ADR-0195](docs/decisions/0195-a-native-binding-is-a-contract-called-through-a-closed-shape-table.md) | Held at `6af4707` ([declaration](docs/declarations/m2.md)) |
| G-078 | held | Wasm components stay the isolated boundary: explicit imports and capabilities only, canonical value and resource types, simulation with replacement capabilities | G-049, G-072 | [ADR-0128](docs/decisions/0128-there-are-two-foreign-boundaries.md), [ADR-0196](docs/decisions/0196-a-component-is-instantiated-with-wizzy-callables-and-nothing-else.md) | Held at `6af4707` ([declaration](docs/declarations/m2.md)) |
| G-079 | held | Foreign-boundary evidence classes `checked` (spelled `proved` until [ADR-0208](docs/decisions/0208-two-corrections-close-the-claims-audit.md)), `trusted-native`, `opaque-native`, and `component-enforced` surface in queries, `wzi capabilities`, manifests, the lockfile, docs, audit mode, and diagnostics | G-072, G-077 (hold), G-078 (hold) | [ADR-0128](docs/decisions/0128-there-are-two-foreign-boundaries.md), [ADR-0197](docs/decisions/0197-evidence-is-a-set-a-wrapper-cannot-shrink.md) | Held at `6af4707` ([declaration](docs/declarations/m2.md)) |
| G-081 | held | Boring host and data semantics: non-UTF-8 and Windows paths, symlinks, case, line endings, encodings, monotonic and wall time, signals, process lifecycle, endianness, stable serialization and hashing, error mapping; and the user-facing file surface is an owned, bounded, handle-based stream, not whole-file reads only | none | [ADR-0184](docs/decisions/0184-a-capability-is-a-value-its-minting-module-narrows.md), [ADR-0185](docs/decisions/0185-a-host-wait-is-a-completion-the-driver-reports.md) | Held at `6af4707` ([declaration](docs/declarations/m2.md)) |
| G-082 | held | A platform seam for Wizard's OS: host tooling and shipped runtime have distinct dependency budgets, host effects go through one target driver, and a `no_std` plus `alloc` runtime path is preserved; the core Wasm format is specified and the Bedrock delivery is tracked under [G-138](#bedrock-integration), while the Component Model stays the only foreign trust boundary (decided 2026-09-06 under [ADR-0128](docs/decisions/0128-there-are-two-foreign-boundaries.md)) | none | [ADR-0199](docs/decisions/0199-two-drivers-two-budgets-one-deferred-output.md) | Held at `6af4707` ([declaration](docs/declarations/m2.md)) |
| G-083 | held | Library gaps with recorded programs close without grammar: `(a..b).reversed()` returns an opaque `Stride` that `for` accepts, `map(Range, f)`, and WZA-015's small prelude gaps `pow`, `List.remove(i)` and `Set.to_list()`. `for` over `Iterator` conformers waits for packages, and `step_by` for a program | none | [ADR-0178](docs/decisions/0178-standard-library-gaps-are-decided-per-gap.md) | Held at `6af4707` ([declaration](docs/declarations/m2.md)) |
| G-134 | held | `std.secrets` joins the minting core under the effect `secrets`, a sibling of `random` that never rolls up under it: `token`, `int`, `wrap`, fixed-time `equal`, explicit `expose`, and the opaque `Secret` holder that renders `<redacted>`, has no `==`, cannot key a map and is zeroed when freed, with a seeded simulation twin; `std.crypto` SHA-256 and HMAC-SHA256 in ordinary Wizzy; `bytes` follows G-049 | G-072 | [ADR-0139](docs/decisions/0139-secrets-are-minted-under-their-own-effect.md), [ADR-0184](docs/decisions/0184-a-capability-is-a-value-its-minting-module-narrows.md) | Held at `6af4707` ([declaration](docs/declarations/m2.md)) |
| G-090 | held | One `supervise`-class construct returns a structured outcome; a panicking child terminates, runs shielded cleanup, discards private state, and reports its chain; policies are propagate, convert, restart, or stop; panics stay uncatchable | G-091, G-134 (hold) | [ADR-0130](docs/decisions/0130-a-bug-kills-a-fault-domain-and-a-supervisor-reports-it.md), [ADR-0198](docs/decisions/0198-a-supervised-body-is-a-task-and-its-fault-is-a-value.md) | Held at `6af4707` ([declaration](docs/declarations/m2.md)) |
| G-098 | held | Runtime benchmarks broaden to parsing, HTTP, crawls, compression, compiler-like graphs, strings, maps, interfaces, channels, startup, size, RSS, and latency on the Linux reference host; the actor workload joins G-094 and the other hosts are G-139 ([ADR-0200](docs/decisions/0200-the-integrator-declares-m2-on-what-a-tier-runs.md)) | none | [ADR-0176](docs/decisions/0176-performance-numbers-are-information-not-doors.md) | Held at `6af4707` ([declaration](docs/declarations/m2.md)) |

### M3: Foundation and Bootstrap Baseline

M3 declares the Foundation and Bootstrap Baseline: a tested internal language level from
which first-party Wizzy code intended to survive, the production self-hosted compiler,
durable libraries and Wizard's OS userland work among it, is owed supported migration
([ADR-0126](docs/decisions/0126-stability-is-earned-in-stages.md)). A pinned project
remains reproducibly buildable from that point, and later changes receive supported
migration; nothing before it owes anyone a migration. G-121 is a standing row: the Gate 1
record cites its `argued` cases, and its later stages follow M4 and G-093
([ADR-0239](docs/decisions/0239-seven-corrections-close-the-gate-1-audit.md)).

**Gate:** [Gate 1: Foundation and Bootstrap Baseline](docs/launch/readiness.md#gate-1-foundation-and-bootstrap-baseline).
The former v0.3 exit gate enters it as one checkbox: the M2 package slice held. The
prerequisite Core half, [ADR-0085](docs/decisions/0085-the-core-gate-is-an-executable-relation.md)'s
gate, is checked as [ADR-0204](docs/decisions/0204-the-core-gate-is-an-exhaustive-match-and-corpus-coverage.md)
states: every variant of every AST enum maps to the Core rules that give it meaning, and
every Core rule is claimed by a passing corpus program or named as reached by a Rust test; the gate
record is immutable and names commit, toolchain, language level, corpus, evidence status,
known limitations, and migration policy. The integrator holds the gate, with no owner
declaration, once every box holds at one revision
([ADR-0218](docs/decisions/0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md)).

The internal migration rehearsal is a disposable candidate-corpus exercise using real
diagnostic fixes, before/after compiler checks, and transactional rollback evidence. It
does not declare a supported language level. G-111 records the first supported internal
level; G-116 builds the persistent compatibility modes and cross-level package machinery
against that baseline before a supported transition or the public preview. Rehearsal
fixtures do not create an earlier compatibility epoch
([ADR-0126](docs/decisions/0126-stability-is-earned-in-stages.md#migration-status)).

| ID | Status | Decision | Depends on | Record | Acceptance |
| --- | --- | --- | --- | --- | --- |
| G-111 | open | The Foundation and Bootstrap Baseline is declared once every M0 record is reconciled, M1 and M2 hold, Core covers every shipped construct, the major claims are audited, one internal migration rehearsal has run, and all four crucibles pass | G-070, G-071, G-072, G-073, G-074, G-075, G-076, G-077, G-078, G-079, G-081, G-082, G-083, G-090, G-098, G-134 | [ADR-0126](docs/decisions/0126-stability-is-earned-in-stages.md), [ADR-0218](docs/decisions/0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md) | An immutable gate record naming commit, toolchain, language level, corpus, evidence status, limitations, and migration policy |
| G-116 | open | Language levels and migrations exist before the preview: manifest level, toolchain pin, old-level parser and checker mode, `wzi fix` migration, ordered `wzi migrate` only where needed, cross-level package policy, compatibility corpus | G-111 | [ADR-0126](docs/decisions/0126-stability-is-earned-in-stages.md), [ADR-0217](docs/decisions/0217-a-package-names-its-language-level-and-a-minimum-toolchain.md) | The self-hosted compiler or a comparably large corpus migrates through a rehearsed synthetic breaking change |
| G-121 | open | Central laws rise above `specified` before strong claims, in order: authority and manifest soundness, value semantics and exclusivity, transfer and cleanup, supervision and quiescence, T5 under multicore, simulation adequacy; no theorem blocks a preview by existing on the list | none | [ADR-0042](docs/decisions/0042-theory-sequencing.md), [ADR-0234](docs/decisions/0234-mechanised-proof-waits-for-core-and-covers-only-the-public-laws.md) | A public formal claim waits for its evidence level; central preview claims get a retained `argued` case and an adversarial test matrix, and the `mechanized` class gates the strongest wording; a Lean 4 development of the first three laws follows M4, built by its own command and never gating a landing |

## v0.4: Self-hosting (M4)

- [Rebuild the compiler](docs/design/compiler-architecture.md#reproducing-the-compiler)
  with `python3 scripts/verify.py bootstrap --out ../wizzy-bootstrap` in a fresh directory.
  Rust stage 0 builds A, A builds B and B builds C. The check requires identical B and C
  images and executables. **M4 requires the declared Foundation Baseline and a language level**
  ([ADR-0126](docs/decisions/0126-stability-is-earned-in-stages.md)): the freeze point is
  the baseline, a form that compiles there has its spelling and meaning frozen for that
  level, and the syntax faucet closes under
  [ADR-0136](docs/decisions/0136-six-ergonomic-changes-close-the-syntax-faucet.md) after
  D17's six forms, so the interval a compiler written in Wizzy needs is the interval the
  baseline creates. Self-hosting closes the compiler and the first-party tools, not the runtime:
  the low-level runtime and code-generation substrate may stay Rust, and the last Rust
  stage 0 is frozen as an auditable seed rather than maintained as a second production
  compiler ([ADR-0127](docs/decisions/0127-self-hosting-closes-the-compiler-not-the-runtime.md)):
  no new language feature lands in it, and it keeps running in the seed replay and the
  two-frontend differential. B ≡ C shows that the compiler reproduces itself, not that the
  shared substrate is right; the checks held with it are G-113's gate
  ([ADR-0225](docs/decisions/0225-the-fixed-point-is-held-with-the-checks-it-cannot-replace-and-the-frozen-seed-keeps-running.md)).
  Removing a spelling the language never accepted does not move the baseline
  ([ADR-0118](docs/decisions/0118-unreleased-migrations-close-with-their-spelling.md)).
- Building A with `wzi build --output ../A` from `compiler/` needs ahead-of-time native (G-109). It and the value
  layout it builds on (G-108) come before the fixed point ([ADR-0180](docs/decisions/0180-two-engines-with-separate-jobs.md)).
- Reproducible builds: the deterministic resolver, source and artifact hashes, toolchain
  identity, target matrix, and reproducibility logs are what make the fixed point a
  retained fact rather than a one-time observation.
| ID | Status | Decision | Depends on | Record | Acceptance |
| --- | --- | --- | --- | --- | --- |
| G-108 | open | How values are laid out in memory: an aggregate's fields live in one block, and a list of copyable values is flat. The VM and native code use different layouts | G-111 | [ADR-0180](docs/decisions/0180-two-engines-with-separate-jobs.md), [ADR-0236](docs/decisions/0236-native-code-holds-machine-values-and-runs-each-task-on-its-own-stack.md) | Every corpus program keeps its output, panic text and cleanup order on both engines, every applicable guest counter law holds (including allocation balance on both engines under ADR-0236 item 11), and a comparison on a named machine is reported |
| G-109 | open | Ahead-of-time native: `wzi build` produces a standalone executable, monomorphized under [ADR-0012](docs/decisions/0012-generics-in-v01.md), with runtime helpers instead of VM fallbacks, and tasks; its record names how the portable image is requested; a launch from an image is derived by the host from the verified image's own code, never from a declaration in the image or from source, and only the libraries of reached and granted bindings load ([ADR-0237](docs/decisions/0237-a-launch-is-derived-from-the-verified-image-it-runs.md)) | G-108, G-111 | [ADR-0180](docs/decisions/0180-two-engines-with-separate-jobs.md) | The corpus and the benchmark programs build to executables that run on a machine without `wzi` and agree with the VM on output, panics and cleanup, including tasks; no body falls back to the VM; a compiled program runs on a runtime crate that does not depend on the checker, and the image codec, the verifier, the native lowering and the runtime live outside the crate [ADR-0225](docs/decisions/0225-the-fixed-point-is-held-with-the-checks-it-cannot-replace-and-the-frozen-seed-keeps-running.md) freezes |
| G-112 | open | The production compiler and first-party tools are written in Wizzy: lexer, parser, lowering, checker, effects, formatter, package driver, diagnostics, query service, CLI, LSP, MCP, and docs; the runtime and codegen substrate may stay Rust; no mechanical transliteration | G-111 | [ADR-0127](docs/decisions/0127-self-hosting-closes-the-compiler-not-the-runtime.md) | The Wizzy compiler passes the same corpus, protocol, package, native, and component gates as stage 0. No library module of graph algorithm helpers exists until a consumer needs one, and such helpers start as plain functions ([ADR-0178](docs/decisions/0178-standard-library-gaps-are-decided-per-gap.md)); [ADR-0207](docs/decisions/0207-the-m4-compiler-uses-typed-ids-until-arenas-land-at-m6.md) names how this row obtains graph domains: typed id tables and serial-keyed maps until `Arena<T>` lands at M6 |
| G-113 | open | The fixed point is reached and retained: Rust stage 0 builds A, A builds B, B builds C, and B and C are byte-identical after explicitly normalized metadata | G-109, G-111, G-112 | [ADR-0127](docs/decisions/0127-self-hosting-closes-the-compiler-not-the-runtime.md), [ADR-0225](docs/decisions/0225-the-fixed-point-is-held-with-the-checks-it-cannot-replace-and-the-frozen-seed-keeps-running.md) | Fixed-point artifacts and logs are retained and reproducible from a clean machine with a hostile input corpus and cross-backend tests; B and C are executables compared on the Linux reference host with an empty normalization list, a non-empty one being a recorded exception; the eleven machine-run checks of ADR-0225 item 1 run green at one revision, and before the Wizzy compiler is the compiler of record the WIR-M verifier checks register types and everything else the engines rely on about an image |
| G-114 | open | An auditable bootstrap seed: the last required Rust stage 0 source, its pinned toolchain and its vendored crates are frozen and documented, and no image is the seed; two feature-complete production compilers are never maintained indefinitely; once the compiler adopts a feature the seed lacks, the chain gains a hop instead of a refrozen seed | G-113 | [ADR-0127](docs/decisions/0127-self-hosting-closes-the-compiler-not-the-runtime.md), [ADR-0207](docs/decisions/0207-the-m4-compiler-uses-typed-ids-until-arenas-land-at-m6.md), [ADR-0213](docs/decisions/0213-ten-corrections-close-the-m3-records-audit.md), [ADR-0225](docs/decisions/0225-the-fixed-point-is-held-with-the-checks-it-cannot-replace-and-the-frozen-seed-keeps-running.md) | The seed is documented and rebuildable, and every hop compiler between the seed and the compiler of record is retained and rebuildable from the seed. Per ADR-0225: the toolchain is checked by its archives' hashes; the compiler of record rebuilt from the seed on a clean machine is byte-identical to the retained one; "never maintained" means no new language feature lands in stage 0, which keeps running in two scheduled jobs, the seed replay (diverse double compilation with stage 0 as the trusted compiler) and the two-frontend differential over the corpus; each hop records the substrate revision it links, and an image format or helper ABI change forces a hop; the image codec, verifier, native lowering and runtime live outside the frozen crate, through G-109's separable runtime; only diversity against rustc itself is post-preview |

## v0.5: First public preview (M5)

The first promoted release delivers these together:
installable signed and checksummed artifacts, the self-hosted compiler, the package,
authority, and interop demonstration, the backend crucible, the algorithm corpus, an
editor path, concise docs, governance, a security contact, and scoped contributor tasks.
The repository is public already, under
the checklist of [ADR-0235](docs/decisions/0235-the-repository-goes-public-when-a-checklist-holds-and-work-lands-on-main-continuously.md);
the first promoted, versioned release comes with this gate. From this
point patch releases preserve valid source, and a breaking preview change occurs only
through a named language-level transition with a migration or a targeted error.

**Gate:** [Gate 2: public preview](docs/launch/readiness.md#gate-2-public-preview).

| ID | Status | Decision | Depends on | Record | Acceptance |
| --- | --- | --- | --- | --- | --- |
| G-115 | open | The first public preview ships as a concentrated proof, and its release is promoted once the gate holds | G-113, G-116, G-117 | [ADR-0126](docs/decisions/0126-stability-is-earned-in-stages.md), [ADR-0235](docs/decisions/0235-the-repository-goes-public-when-a-checklist-holds-and-work-lands-on-main-continuously.md), [ADR-0244](docs/decisions/0244-the-first-preview-offers-x86-64-linux-only.md) | Every Gate 2 artifact is bound to one candidate source SHA, and public copy describes exactly the release contents |
| G-117 | open | Public infrastructure is boring and trustworthy: protected `main`, required CI, release signing and attestation, a vulnerability route, a license inventory, an immutable release record, backup ownership, contributor terms, templates, support boundaries | G-111 | none yet | A public contributor cannot bypass the evidence gates by accident |
| G-123 | open | Novelty claims are exact: Wizzy is a coherent synthesis of proven ideas and current research, and original research is claimed only after a publication-quality search, artifact, and result | G-001 | none yet | No "first" rests on a casual web search; the candidate contributions are listed as candidates |
| G-130 | open | The root story is one falsifiable thesis about designing value semantics, optimized reuse, capture-aware effects, capability security, structured concurrency, and a queryable compiler as one system; AI appears late, as a consequence of richer compiler contracts | G-001 | none yet | A technical reader explains why Wizzy exists without reciting a feature list |
| G-131 | open | The README is a gateway: thesis, one tested program, concrete advantages, install and run, and links; no journal, status matrix, benchmark notes, CLI manual, or disclaimers | G-008 | none yet | The README is substantially shorter and cannot drift from STATUS and this file |
| G-132 | open | The homepage and tour lead with code: hero, program, three technical differences, compiler demo, call to action; no status banner or disclaimer | G-130 | none yet | Visitors meet the language before the evidence, and the evidence stays one click away |
| G-133 | open | Contributor lanes exist before the reveal: fuzzing, transactions, runtime TCB, formal arguments, package security, drivers, native bindings, components, algorithms, docs, editors | G-117 | none yet | Every starter task is bounded, names files, tests, and an exit criterion, and has a maintainer response path |
| G-139 | open | Hosted platform qualification: the host-dependent acceptance of M2 reruns on Windows and macOS, which the project can run only where hosted runners exist | G-073, G-077, G-081, G-098 | [ADR-0200](docs/decisions/0200-the-integrator-declares-m2-on-what-a-tier-runs.md) | The same package graph and the pinned standalone package without Rust (G-073), the native library loaders (G-077), the target matrix (G-081) and the runtime benchmark records (G-098) each pass on a Windows and a macOS runner at one revision, with the records retained |
| G-136 | open | A six-reader semantic-predictability study: six fresh agent sessions predict calls, copies, moves, suspension, cleanup, authority, and UFCS resolution on unfamiliar snippets; the result shows whether agents predict Wizzy, not whether programmers do | G-030 | [ADR-0166](docs/decisions/0166-the-reader-study-gates-the-public-preview.md), [ADR-0218](docs/decisions/0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md) | Six fresh agent sessions, each in a clean environment with only the snippets and the reader sheet, predict behavior on 16 unfamiliar snippets with fixed executable answer keys, first from source and then with normal tools, and their transcripts are retained; record calls, copies/moves, effects, suspension, cancellation, cleanup and transfer, confidence, reasoning and disagreements. Two independently repeated material misconceptions, or one reproducible unsafe conclusion surviving normal tooling, require a documented repair and follow-up before sign-off; prefer simpler defaults, diagnostics and hover, with semantic changes following the ADR process, or the migration law after the Foundation Baseline |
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
is fixed before the Foundation Baseline by [ADR-0206](docs/decisions/0206-a-graph-domain-is-a-tagged-value-whose-handles-are-checked-positions.md) and whose
remaining work is here: the types already compile, so level `2026` holds them;
the M4 compiler's route to it is [ADR-0207](docs/decisions/0207-the-m4-compiler-uses-typed-ids-until-arenas-land-at-m6.md). Supervision
matures from the minimal boundary M2 ships into the operability tooling a long-running
service needs. Package-manager integrations start only after G-115 has proved the
release archives on clean machines: they install the exact checksummed, attested release
assets and never become a second build or publication path. These are committed directions,
not reasons to hold the release: a blocker
named in Gate 2 pulls an item earlier, and nothing else does.

| ID | Status | Decision | Depends on | Record | Acceptance |
| --- | --- | --- | --- | --- | --- |
| G-093 | open | Multicore scheduling behind the green-task model: work stealing or equivalent, task-local data confined, migration establishing the happens-before edge, cross-thread allocation and free supported; schedule independence under multicore is a [decision point](#decision-points) | G-115 | [ADR-0135](docs/decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md) | TSan stress, scheduler model tests, fairness and latency bounds, cancellation under migration, the non-atomic RC premises, multi-platform load tests; the four obligations the model establishes are recorded before implementation in [design/concurrency.md](docs/design/concurrency.md): confinement of task-local places under migration, promotion only at actor-state and expert-cell construction, the expert module's sharing semantics, and the memory-order edge of the park, steal and resume handoff with the delayed-free allocator; T5 is re-argued on that premise under ADR-0135, with DRF-à-la-Mode as a template whose own premises are recorded beside it, and stays `specified` until then |
| G-094 | open | Actors are the normal shared-service abstraction: isolated state serialized by the runtime, colorless calls, specified mailbox bounds, backpressure, cancellation, supervision, placement, reentrancy, and shutdown | G-093, G-115 | [ADR-0135](docs/decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md), [ADR-0232](docs/decisions/0232-an-actor-serves-one-call-at-a-time-and-every-call-waits-for-its-reply.md) | Cache, connection manager, registry, worker pool, and actor-to-actor failure under multicore simulation and replay; the actor workload of the runtime benchmarks, moved here from G-098 |
| G-095 | open | Direct shared memory lives in an expert library: closure-guarded cells, atomics, and synchronization whose access cannot escape, with suspension while holding access rejected and a stated panic law | G-093, G-115 | [ADR-0135](docs/decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md) | Counters, a read-mostly index, a contended cache, native integration, deadlock and poison diagnostics |
| G-096 | open | The owned graph platform: `Arena<T>` with typed generational handles and a standard `Graph<Node, Edge>` layer; the arena owns storage, handles are values, relationships may cycle, stale access is checked, dropping the arena reclaims the domain | G-115 | [ADR-0131](docs/decisions/0131-identity-lives-in-an-owned-graph-domain.md), [ADR-0206](docs/decisions/0206-a-graph-domain-is-a-tagged-value-whose-handles-are-checked-positions.md) | Compiler symbol graph, cyclic workflow graph, parent and back edges, deletion and reuse, stale handles, large traversal, persistence round-trip; paired scenarios exercise the laws ADR-0206 fixes, with its programs as their worked examples: a handle issued before a value-semantic copy of a domain resolves in both copies, an insertion made after the copy by one of the copies does not resolve in the other (two copies that each insert are indistinguishable under any pure design, as ADR-0206 states), an unrelated domain built with a different tag, with a matching slot and generation, is rejected, removal followed by reuse is stale, and a persistence round trip preserves coordinates while merging a loaded domain into a live one remaps handles explicitly, and a node removed from a graph with linear link payloads hands back those payloads ([ADR-0213](docs/decisions/0213-ten-corrections-close-the-m3-records-audit.md)); logical retirement of a domain and the bounded reclamation of its payloads under ADR-0140 are observed apart |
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
separately rather than tied to source 1.0 by accident; central safety and security claims have evidence appropriate to their
wording; and any implementation detail that preserves observable contracts may still be
replaced.

**Gate:** [Gate 3: 1.0 stability](docs/launch/readiness.md#gate-3-10-stability). No
ledger item is homed at M7: the Wizard's OS userland is built on the M2 platform seam
(G-082) and the M6 platform, and the 1.0 evidence is the accumulated acceptance of every
earlier row plus the survival list above. An M7 row is added by a record, not by
inheritance.

## Bedrock integration

G-138 is a separate Wizard's OS track, not a requirement for M0 to M5.
Scalar Wasm emission is not evidence that a module runs on Bedrock.

| ID | Status | Decision | Depends on | Record | Acceptance |
| --- | --- | --- | --- | --- | --- |
| G-138 | open | Complete the `wzi build` core Wasm output whose imports map onto `TargetDriver` and have the OS owner bind its adapter to a named Bedrock revision | G-082, G-109 | [ADR-0199](docs/decisions/0199-two-drivers-two-budgets-one-deferred-output.md) | One core module runs on the bound OS adapter with the same output as the VM |

### Open questions for language design and portability

These questions add no release gate. Each needs a program that exposes the tradeoff
before it can justify a language change.

- **Can readers predict a change?** Start with a sequential transformation, run
  parts concurrently and cancel one part. Which copies, effects and cleanup can
  a maintainer predict from the code? Keep human evidence separate from the
  agent predictions in G-136 and from the cost of running the program.
- **Can tools teach the language?** Compare a checked guide and ordinary diagnostics
  with the same material plus compiler queries on unfamiliar edits. Count correct
  repairs, invented APIs and missed effects under equal budgets. Prior training
  exposure is unknown. Prefer a better explanation when the semantics are sound.
- **What survives a target change?** For the same exported function, distinguish
  its types and possible effects from the handles a host actually grants. Compare
  results, failures and cleanup after the caller changes. A native port would need
  its own evidence beyond G-109 and the Wasm comparison in G-138. The host still
  decides what the caller may use.
- **What does a stopped task leave waiting?** `supervise` contains a panic, a
  resource limit or a component trap and closes what the failed task owned. Its
  [rule](docs/spec/07-errors.md#supervised-domains) does not mention a task outside
  the boundary that was waiting to exchange an answer with the failed one. Take two
  tasks and two channels of capacity 0. Stop a supervised task after its send is
  accepted and before it receives the reply. Which tasks wait, and what does the run
  report when it ends? What does a service report if it keeps listening? Deadlock
  detection covers a run in which every task is blocked and no host operation is
  outstanding. This question is about a wait that lasts while the program can still
  go on.
- **Through what can one task affect another?** Two tasks never own access to the
  same mutable place (`specified` as T5), so they meet elsewhere: channels, scopes
  and task handles, the memory budget, the schedule, revocation, process exit and
  whatever the host shares. Can that list be written down and kept complete as
  features arrive? Run a supervised task that allocates, first alone and then beside
  a task that holds most of the memory budget. Compare what `supervise` returns.

## Theory track (parallel to all milestones, ADR-0023 as amended by ADR-0125, sequenced by ADR-0042)

**Wizzy Core's executable relation gates M2, and no theorem gates a milestone** ([ADR-0042](docs/decisions/0042-theory-sequencing.md),
[ADR-0085](docs/decisions/0085-the-core-gate-is-an-executable-relation.md),
[docs/design/formal.md](docs/design/formal.md)). The closed relation exists
([docs/formal/core.md](docs/formal/core.md)), and its coverage of the shipped surface is
checked by an exhaustive match over the AST and the corpus
([ADR-0204](docs/decisions/0204-the-core-gate-is-an-exhaustive-match-and-corpus-coverage.md)).
Which propositions are `argued` in [docs/formal/arguments.md](docs/formal/arguments.md) is
stated once, in the Proofs row of [STATUS.md](STATUS.md), and nothing is `mechanized`.

- **Gates M2: Wizzy Core executable relation (held)**
  ([docs/formal/core.md](docs/formal/core.md)).
  Syntax, typing with capture-set effects, call-by-value-result for `inout`, exclusivity,
  linearity for resources, a fuel-metered concurrent semantics, marks, and the mode
  vocabulary, covering what has *shipped*. No proof assistant was required
- **Then, in track order, gating nothing**: proofs of T1 type soundness, T2
  authority/capture soundness, T3/T4 value semantics and exclusivity, T5 race freedom,
  T6 production preemption, and T7 scope/termination quiescence, beside T8 capability
  safety, T9 manifest soundness, T10/T11 transfer and cleanup, T12 fault containment and T13
  simulation adequacy, with the evidence class STATUS.md's Proofs row gives each. G-121 fixes the order in
  which they rise, and a retained `argued` case is a page in `docs/formal/` beside the relation
  ([ADR-0204](docs/decisions/0204-the-core-gate-is-an-exhaustive-match-and-corpus-coverage.md))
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
- **Manifest soundness**: `argued` as T9 over a public function's ceiling, with authority
  soundness and capability safety (law 1 of G-121), under the premise that a restricted launch
  refuses every native reach no `native:` grant names
- Imported, not re-proven: Perceus garbage-freedom, drop-guided reuse, TRMC (the Koka
  line's published proofs cover the algorithms we specified)

Six more each look like a first: the published prior art stops one step short, or no prior
art was found ([ADRs 0026 to 0037](docs/decisions/README.md)). None gates a release; one is
deliberately a race. The absences come from web-research passes, not a human search of the
venues that would carry the work, so each row reads *no treatment was found*, not *none
exists*; any row promoted to an unqualified first carries the search that justifies it, and
G-123 keeps the promotion conservative
([alignment record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/alignment-2026-09-03.md)).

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
and only the named remainder waits for the evidence that decides it. A closed decision
point is kept in the record that closed it: [ADR-0134](docs/decisions/0134-systems-numerics-and-bytes-are-ordinary-types.md), [ADR-0189](docs/decisions/0189-a-package-is-a-directory-resolved-by-minimal-version-selection.md), [ADR-0190](docs/decisions/0190-the-install-diff-has-six-facts-three-dispositions-and-one-hard-line.md), [ADR-0206](docs/decisions/0206-a-graph-domain-is-a-tagged-value-whose-handles-are-checked-positions.md), [ADR-0207](docs/decisions/0207-the-m4-compiler-uses-typed-ids-until-arenas-land-at-m6.md), [ADR-0210](docs/decisions/0210-neither-borrowing-across-helper-calls-nor-closure-set-dispatch-joins-the-pass-set.md), [ADR-0216](docs/decisions/0216-an-aggregate-is-one-block-and-a-list-of-scalars-is-flat-in-one-layout.md), [ADR-0217](docs/decisions/0217-a-package-names-its-language-level-and-a-minimum-toolchain.md), [ADR-0185](docs/decisions/0185-a-host-wait-is-a-completion-the-driver-reports.md), [ADR-0129](docs/decisions/0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md), [ADR-0198](docs/decisions/0198-a-supervised-body-is-a-task-and-its-fault-is-a-value.md), [ADR-0232](docs/decisions/0232-an-actor-serves-one-call-at-a-time-and-every-call-waits-for-its-reply.md).

| Decision | Decided when | Owner | Candidates on file |
| --- | --- | --- | --- |
| Whether the verification dial reports a verdict per clause, and whether an opt-in proving notch returns | The record that brings refinement and contract checking back from [Roadmap subtraction](#roadmap-subtraction) | [ADR-0036](docs/decisions/0036-verification-dial.md) | A query that answers, for every `requires`, `ensures` and `where` clause, whether it was discharged statically, is checked at run time, or lies outside the decidable fragment, as [Vera](https://github.com/aallan/vera) reports its tiers; an off-by-default `wzi prove` over quantifier-free obligations, where a tool proposes invariants and the prover checks them, as in [MoonBit 0.9](https://www.moonbitlang.com/blog/moonbit-0-9-release) and Lean's `mvcgen`. The default build stays solver-free and quantifiers stay out either way |
| Whether a program can ask for schedule independence under multicore, and how | M6's design, with G-093 | [ADR-0182](docs/decisions/0182-scope-deterministic-leaves-the-language.md) | Tasks with no channels and no nondeterministic effect; Kahn's one-sender, one-receiver rule from channel ends owned as resources; both unbuilt and unproved |
| How reference counts and park, wake, cancel and shielded cleanup stay sound on several workers | M6's design, with G-093 | [ADR-0135](docs/decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md) | A value that turns atomic when it first crosses a worker, its cost shown by `wzi explain-memory`; a model-checked specification of the scheduler protocol beside the simulation driver, with a broken variant that must produce a counterexample |
| What the runtime asks of Bedrock under multicore and on the OS driver | G-082's driver record, with G-093 | [ADR-0128](docs/decisions/0128-there-are-two-foreign-boundaries.md) | Placement and preemption hints, a low-latency scheduling class, per-process handle tables with rights, ring I/O with cancel or abandon, timer wakeups, and a write-then-seal code primitive only if native code is generated on the OS |
| Whether service benchmarks report tail latency | The first long-running service benchmark, at G-094's acceptance | [ADR-0176](docs/decisions/0176-performance-numbers-are-information-not-doors.md) | p99 and p99.9 per request beside throughput, reported as information |
| Whether `wzi run` uses native code the way `go run` does | Once native compilation is fast and cached, after G-109; a direction, not a commitment | [ADR-0180](docs/decisions/0180-two-engines-with-separate-jobs.md) | Keep the VM; compile and cache behind `wzi run` |
| Registry metadata freshness: how a client refuses a rolled-back or frozen `owners.toml` or `versions.toml`, and a `yanked` mark no signature covers | Before any public registry exists, at the public-preview milestone | [ADR-0192](docs/decisions/0192-package-integrity-is-identity-signature-and-drill.md), [ADR-0223](docs/decisions/0223-eight-corrections-close-the-security-audit.md) | A registry-signed snapshot under a new protocol version, with a monotonic version, an expiry and the sha256 of every package's `owners.toml` and `versions.toml`, whose highest version each lock records so `wzi add` and `wzi update` refuse a lower or expired one; or a versioned snapshot with no expiry, which stops rollback and says it does not stop a freeze |
| Diverse double compilation against rustc itself, through mrustc or another Rust implementation | After the first public preview; diverse double compilation with stage 0 as the trusted compiler is G-114's seed replay ([ADR-0225](docs/decisions/0225-the-fixed-point-is-held-with-the-checks-it-cannot-replace-and-the-frozen-seed-keeps-running.md)) | G-114, [ADR-0127](docs/decisions/0127-self-hosting-closes-the-compiler-not-the-runtime.md) | None needed before then |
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
- diverse bootstrap trust against rustc itself (the decision point beside G-114)
- package-manager distribution after the first public release (G-118)

**Deferred from active scope**

- tagged strings (`sql"..."`, `html"..."`) ([ADR-0064](docs/decisions/0064-tag-protocol-deferred.md)):
  the feature stands and the guarantee is
  decided, but ADR-0064 struck the protocol a tag receives and recorded no replacement,
  and the explicit interfaces of
  [ADR-0133](docs/decisions/0133-an-interface-is-conformed-to-explicitly.md) now exist.
  ADR-0064's reopening condition has not fired: Wizzy still has neither user-written
  trait implementations nor a typed dynamic value. The tag protocol still needs a
  decision before implementation. The lexical form is **not** reserved, and does not
  need to be: `sql"..."` is
  refused today as an unknown name beside a string, and giving a rejected form meaning
  later takes nothing from anyone
  ([ADR-0122](docs/decisions/0122-the-freeze-covers-what-compiles.md),
  [sketch](examples/future/tagged_strings.wzi))
- a fixed-size array type ([ADR-0022](docs/decisions/0022-shortcuts.md))
- `query fn`, whose word stays reserved ([ADR-0035](docs/decisions/0035-query-fn.md))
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
