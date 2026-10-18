# Wizzy Roadmap

Sequencing rule: **design from programs inward.** Each milestone ships the spec and
examples first, implementation second, and no later milestone is declared held until its
gate is met. Nothing on this roadmap silently overrides an accepted decision: records live
in [docs/decisions/](docs/decisions/), revisiting one requires new evidence and a
superseding record. The closure of the Godfile source program is indexed by the
[reconciliation record](docs/research/godfile-reconciliation-2026-09-04.md).
[STATUS.md](STATUS.md) states what is true of the tree today; this file owns future work.

Start with the [program map](#program-map), then the
[Foundation work](#v03-foundation-m0-to-m3) and its acceptance rows. The
[decision points](#decision-points) identify deferred choices; the
[historical phases](#historical-implementation-phases) retain earlier checkpoints.

## Program map

The program is dependency-ordered. Later work may prototype early, but no milestone is
declared held out of order. Versions name gates, not maturity: `v0.3` is the version whose
exit is the Foundation and Bootstrap Baseline, not a promise about what a `v0.3` compiler
is fit for. The source program was the
[godfile of 2026-09-03](docs/research/archive/godfile-2026-09-03.md); it is now a retired research
record. Every one of its ledger items has exactly one row in the milestone tables below,
and the [reconciliation](docs/research/godfile-reconciliation-2026-09-04.md) accounts for
its remaining sections. [GOVERNANCE.md](GOVERNANCE.md) says how a row is added, moved, or
removed.

| Milestone | Version | Scope | Gate |
| --- | --- | --- | --- |
| M0 | v0.3 | Law reconciliation: [ADR-0125](docs/decisions/0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md) to [ADR-0136](docs/decisions/0136-six-ergonomic-changes-close-the-syntax-faucet.md), this map, and the milestone tables | The M0 slice green: records, index, matrix, staged thesis and status, and the program tests; held 2026-09-06 ([declaration](docs/research/milestone-declarations-2026-09-06.md)) |
| M1 | v0.3 | G-020 and G-021 open the compiler repairs; after G-020 through G-028 hold, explicit interfaces lead the corpus-driven batch of D17's six forms, systems numerics and `Bytes`, stored-function effect rows, and `Transfer` | The M1 delivery stages qualify current execution paths; all non-standing M1 rows hold, and later boundary stages remain explicit |
| M2 | v0.3 | Attenuation, host modes, packages, sandboxed build plugins, the native C ABI, Wasm components, and the minimal supervised fault boundary | The G-072 threat model at entry; at exit, a sandboxed third-party package installed, capability-audited, and run with attenuated authority end to end |
| M3 | v0.3 exit | The Foundation and Bootstrap Baseline: a declared internal language level and its immutable gate record | [Gate 1](docs/launch/readiness.md#gate-1-foundation-and-bootstrap-baseline) |
| M4 | v0.4 | The self-hosted compiler and the A builds B builds C fixed point | B and C byte-identical after normalized metadata, reproducible from a clean machine |
| M5 | v0.5 | The first public preview; repository visibility and the first promoted release happen together | [Gate 2](docs/launch/readiness.md#gate-2-public-preview) |
| M6 | after the preview | Multicore, supervision maturity, actors, expert shared memory, graph domains, and package-manager distribution | Each M6 row's acceptance under multicore simulation and replay, or its stated clean-machine distribution check |
| M7 | 1.0 | The Wizard's OS userland and the 1.0 evidence | [Gate 3](docs/launch/readiness.md#gate-3-10-stability) |

Rows in the milestone tables read: **Status** as `held` or `open`, **Decision** in one
line, **Depends on** as the ledger ids that must hold before the row starts and, marked
`(hold)`, those that must also hold before it is declared held, **Record** as the accepted
decision that carries the item or `none yet` where the item is engineering under existing
law, and **Acceptance** as the condensed test. The G-020 and G-021 records are written in
their own slices.

A row is `held` when the owner has declared its acceptance met, and its Acceptance links
the declaration that binds the revision and the limitations; every other row is `open`.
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
slice is built (M2), and the baseline is declared (M3). The former "everything interesting
at once" v0.3 bucket is gone: what is not in a table below is in
[Roadmap subtraction](#roadmap-subtraction).

### M0: Law reconciliation

**Pre-package foundation (held, history)**: ADR-0081/0082 opaque representation,
structural `Copy`/linearity, and one unwind; ADR-0080 nominal capture summaries;
ADR-0083's shared production/simulation/replay driver and deterministic scopes; ADR-0085's
closed Core relation and executable rule index. The generated prelude inventory is the
exact compiler-owned standard surface. This is the completed boundary before packaging
and the outer library ring begin.

**The M0 package**: the twelve records
[ADR-0125](docs/decisions/0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md)
to [ADR-0136](docs/decisions/0136-six-ergonomic-changes-close-the-syntax-faucet.md) carry
the eighteen owner decisions of the godfile into law; the decision index and the
[foundation law matrix](docs/research/foundation-law-matrix.md) are updated; the thesis
and the status block are staged rather than restated; [GOVERNANCE.md](GOVERNANCE.md), the
[interaction matrix](docs/design/interactions.md), and the
[security audit ledger](docs/research/security-audit-ledger-2026-09-04.md) are created;
this map and the tables below replace an issue tracker until publication. No feature work
outside M1 and M2 starts while M0 is open.

**Gate:** the M0 slice green: `cargo fmt`, clippy, the corpus, the site checks, and the
program tests (`crates/wizc/tests/program.rs`, `records.rs`, `thesis.rs`).

**Held on 2026-09-06.** The owner declared M0 held. The [declaration record](docs/research/milestone-declarations-2026-09-06.md)
binds the revision, the Windows GNU and Linux gate results, the tests each row names, and
the limitations; the three tests G-001, G-006 and G-008 name and ADR-0126's readiness test
were added first, in `4ca7d58`.

| ID | Status | Decision | Depends on | Record | Acceptance |
| --- | --- | --- | --- | --- | --- |
| G-001 | held | Frontier-first, human-first, evidence-bound is the governing stance; technical leverage leads and readability is a delivery constraint | none | [ADR-0125](docs/decisions/0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md) | One staged two-paragraph thesis on every public surface; tests forbid the retired phrases, unqualified novelty, and readability-only positioning ([declaration](docs/research/milestone-declarations-2026-09-06.md)) |
| G-002 | held | An identity register classifies every major choice as identity, baseline contract, current implementation, experiment, or deferred, with the evidence needed to reopen it | G-001 | [ADR-0125](docs/decisions/0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md) | Colorless suspension, value semantics, ordinary-heap acyclicity, progressive self-hosting, two foreign boundaries, authority defaults, supervision, interface conformance, and the concurrency hierarchy each have exactly one class in [docs/vision.md](docs/vision.md) ([declaration](docs/research/milestone-declarations-2026-09-06.md)) |
| G-003 | held | Feature subtraction is a gate: every proposal is scored on the nine rubric rows and a feature with no accepted program cannot enter an active milestone | G-001 | [ADR-0125](docs/decisions/0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md) | [CONTRIBUTING.md](CONTRIBUTING.md) carries the rubric and the closing question; the v0.3 bucket is replaced by these tables ([declaration](docs/research/milestone-declarations-2026-09-06.md)) |
| G-004 | held | One launch gate becomes three: Foundation, public preview, and 1.0 stability | none | [ADR-0126](docs/decisions/0126-stability-is-earned-in-stages.md) | Each gate in [readiness.md](docs/launch/readiness.md) names exact artifacts, claims, compatibility promises, and non-blocking future work ([declaration](docs/research/milestone-declarations-2026-09-06.md)) |
| G-005 | held | Every safety, performance, or security sentence carries one of the closed evidence classes, and the check is mechanical | none | [ADR-0125](docs/decisions/0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md) | `crates/wizc/tests/claims.rs` rejects a claim without a class or with wording stronger than its class; a release record binds claims to one SHA ([declaration](docs/research/milestone-declarations-2026-09-06.md)) |
| G-006 | held | The root `Caps` fact is stated exactly: a permitted launch hands `fn main(caps: Caps)` an unforgeable root, nothing narrows it below the entry, and no standard-library operation takes one | none | [ADR-0123](docs/decisions/0123-a-root-grant-is-what-was-checked-and-permitted.md) | Tests forbid both the stale "capability values do not exist" wording and any attenuation or package-approval overclaim ([declaration](docs/research/milestone-declarations-2026-09-06.md)) |
| G-007 | held | Owner-led governance before 1.0: the owner is the final design authority, public reaction is evidence rather than a vote, and delegation follows demonstrated judgment | none | [ADR-0125](docs/decisions/0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md) | [GOVERNANCE.md](GOVERNANCE.md) states the proposal, escalation, supersession, release-ownership, and conflict paths ([declaration](docs/research/milestone-declarations-2026-09-06.md)) |
| G-008 | held | [STATUS.md](STATUS.md) is the sole current-state source, this file owns future work, and README and the site stage both | none | none yet | `crates/wizc/tests/thesis.rs` holds the status block single-sourced for root capability, self-hosting, packages, Wasm, multicore, graph domains, and proofs ([declaration](docs/research/milestone-declarations-2026-09-06.md)) |

### M1: Foundation repair and the final pre-baseline surface

M1 opens with the two compiler repairs the godfile names as the first code-facing batch:
G-020 removes the 256 MiB compiler stack contract, and G-021 makes speculative inference
one transaction. The opening repairs do not by themselves open the surface batch.
[ADR-0133's migration sequence](docs/decisions/0133-an-interface-is-conformed-to-explicitly.md#migration-status)
requires G-020 through G-028 to hold before explicit interfaces (G-046) are declared held
as the first item of that corpus-driven batch; G-046 starts once G-020 to G-022 hold
([ADR-0149](docs/decisions/0149-a-row-starts-on-its-design-and-holds-on-its-evidence.md)),
and the other batch rows and G-031 start on the implemented interface and query contracts
and hold after G-046 and G-028
([ADR-0162](docs/decisions/0162-the-surface-batch-starts-on-the-implemented-interface-contract.md)).
The repair and hardening rows follow their stated
dependencies; their numeric order does not require serial implementation. The Status
column says which of G-020 through G-028 hold, and the
[declaration of 2026-09-06](docs/research/milestone-declarations-2026-09-06.md) binds the
evidence for those that do; G-046 is declared only when every one of them is `held`. Each
of those rows states what holding means (decided 2026-09-06): G-028 holds at its 100K-line
tier, and its 1M-line tier gates the Foundation Baseline instead of the batch. The
[frontier integration record](docs/research/frontier-review-integration-2026-09-07.md)
of 2026-09-07 sharpens the acceptance of G-023, G-028, G-031, G-047, G-051 and G-092
below and schedules nothing new.

After interfaces, the remaining accepted surface comprises D17's six forms
([ADR-0136](docs/decisions/0136-six-ergonomic-changes-close-the-syntax-faucet.md)),
systems numerics and `Bytes` ([ADR-0134](docs/decisions/0134-systems-numerics-and-bytes-are-ordinary-types.md)),
stored-function effect rows, and `Transfer`
([ADR-0132](docs/decisions/0132-a-resource-may-move-between-tasks-atomically.md)). Their rows
carry the remaining dependencies. D17 lands as one package, and the syntax faucet closes
under G-055 before the baseline; no additional surface is admitted by this sequencing.

**AI compiler API (the queries below ship; partial-program execution is deferred)**
([spec/04](docs/spec/04-expressions-and-control-flow.md),
[design/compiler-architecture.md](docs/design/compiler-architecture.md)): typed holes
(`???`) check as the type that belongs there, warn rather than error, never cascade,
exempt their function's `uses` clause from checking, and trap identically on both
backends when reached; `holes` and `fits` rank what would fill one (what already has
the type, then what would after a call) and drop any candidate whose effects the
enclosing clause does not allow. `expected_type(position)` and
`allowed_effects(position)` shipped with the query API, and `context_for(hole)` joins
them ([ADR-0029](docs/decisions/0029-marked-core.md)). Partial-program execution
(running *around* a hole rather than trapping at it, the marked calculus taken all the
way to execution) is deferred from active scope under
[Roadmap subtraction](#roadmap-subtraction); M1 ships the queries and the M1 checker
repairs keep the hole machinery inside the G-021 transaction. The other half of
[ADR-0023](docs/decisions/0023-theory-first.md) decision 5, a prefix-typability query,
is built in M1 as G-031 (decided 2026-09-06).

**Effect rows in function types** (`fn() -> T uses net`), so an effectful function
value can be stored or returned, the rank-1 boundary v0.2 draws. Rows are ordered by
set inclusion, and that is the only subtyping in the language
([ADR-0037](docs/decisions/0037-surface-forks.md) §4). Parameter callbacks stay
implicitly capture-polymorphic; a stored bare `fn(A) -> B` stays authority-free unless a
row is written or inferred, and tools label that position-dependent rule where the
function type is shown (G-047). `Json` as an additional derived trait
([ADR-0027](docs/decisions/0027-serialization.md)) lands in M1 after interfaces qualify.
G-046's serializer and decoder crucible uses explicit ordinary interface codecs to
qualify dispatch; it does not require derived JSON. M1-S3 extends that program with
derived codecs and ordinary `std.json`, including wide numerics and bytes from M1-S2.

**Gate:** the [M1 delivery stages](#m1-delivery-stages) qualify the tree walker, VM and
native tier where named, with applicable retained fuzz and resource-budget evidence and
the syntax faucet closed. Every row below holds except the standing G-029, G-092,
G-110 and G-120 obligations, whose M1 stages must qualify and whose later stages remain
open. [ADR-0155](docs/decisions/0155-milestone-evidence-follows-delivery-stages.md)
records this boundary; it removes no acceptance clause and declares no row held.

The interrupted [WZAUDIT suite](evals/leetcode/README.md) is the ongoing algorithm and
tooling evaluation for G-056 and G-110. Its
[integration record](docs/research/audit-suite-integration-2026-09-05.md) assigns recovered
findings, missing reviews, harness work, research, and performance comparisons to these
existing rows. Its historical observations remain evidence even after a repair; a current
pass requires a new source-bound result and cannot be inferred from an author's status.

| ID | Status | Decision | Depends on | Record | Acceptance |
| --- | --- | --- | --- | --- | --- |
| G-020 | held | Public `wizc` APIs run on the caller's ordinary thread stack; `on_big_stack` and its duplicates go | G-001, G-002, G-003, G-004, G-005, G-006, G-007, G-008 | [compiler traversal repair](docs/research/compiler-stack-repair-2026-09-05.md) | Maximal legal nesting and near-limit inputs pass `check`, `fmt`, LSP, MCP, docs, VM, and native preparation on the platform default stack; stack use is measured by the CI runner, which hosted jobs have never executed and the local Windows GNU and Linux gates run in its place; no code calls `stack_size` to make correctness possible. The local evidence is bound by the [declaration](docs/research/milestone-declarations-2026-09-06.md); the hosted matrix is a recorded limitation |
| G-021 | held | One inference transaction owns every speculative checker mutation; transactions nest and nothing mutates outside them | G-001, G-002, G-003, G-004, G-005, G-006, G-007, G-008 | [transaction ownership and evidence](docs/research/inference-transactions-2026-09-05.md) | Randomized candidate order, nested probes, and injected early exits leave diagnostics, types, and bindings identical to a checker that never probed ([declaration](docs/research/milestone-declarations-2026-09-06.md)) |
| G-022 | held | Checker modules are split by state ownership after G-021: probing, patterns, exclusivity, marks, hole fits, and existing trait obligations; G-046 adds user-declared interface obligations | G-021 | [checker-owner checkpoints](docs/research/inference-transactions-2026-09-05.md#module-ownership-after-the-transaction-repair) | Each module has one state owner and unit tests; no cyclic helper modules and no duplicated semantic rule ([declaration](docs/research/milestone-declarations-2026-09-06.md)) |
| G-023 | open | Independent semantic oracles stand beside the backend differential: metamorphic tests, a small-step Core reference, per-pass WIR invariants, translation validation for native regions | G-021 | [bounded Core, scalar and ownership oracles; bytecode structure](docs/research/semantic-oracles-2026-09-05.md); [program-owned abnormal-exit plans, ADR-0145 step 1](docs/research/wirm-plans-2026-09-22.md); [implemented and tested continuation ownership correction](docs/decisions/0152-inserted-instructions-use-continuation-ownership.md); wider gate open | Seeded mutation finds inserted wrong shared semantics; every lowering pass names the property it preserves; no differential is cited as sole evidence for a law. Holds when metamorphic relations for five transformation classes (rename, reorder independent items, inline a `let`, extract a function, add a dead branch) agree on both backends over the generated corpus, every lowering pass has a debug-mode invariant check, the small-step Core reference and native translation validation keep their stated scalar scope, and the two depth-budget gaps the [Core index](docs/formal/core-index.md#guest-depth-extension) names have fixtures. The validation ladder is fixed (decided 2026-09-07 from the [frontier integration record](docs/research/frontier-review-integration-2026-09-07.md)): first, structural and dataflow checks around the existing WIR transformations, adding definite initialization, owner disposition, borrow validity, scope and cleanup balance, metadata alignment and pointwise representation facts to the bytecode validator; second, independent semantic references widened from the 24-input ownership model and the 96-program Core model toward calls, loops, captures, abnormal cleanup and suspension, each stating its admitted subset; third, bounded native translation checks over a named scalar and control subset with explicit arithmetic and failure semantics. Every pass keeps a row in the [pass-contract table](docs/design/compiler-architecture.md#pass-contracts) naming its preconditions, preserved observations, permitted changes, refusal or fallback and evidence owner, and a negative control is required at every level: a deliberately wrong transformation, applied in an isolated checkout as the retained sensitivity experiments were, is caught by the independent expectations, and no production pass is weakened to show it. Alive2 and VeriISLE are precedents for the third level, not validators for WIR; structural verification, finite conformance and bounded validation remain different claims, and none of them moves a theorem out of `specified` |
| G-024 | open | Compiler resource exhaustion is a designed failure: hostile source yields bounded diagnostics, never an abort, hang, or allocation explosion, and long-lived compiler and editor state stays bounded across repeated operations, discarded candidates and cancellation | G-020 | [ADR-0143](docs/decisions/0143-the-compiler-owns-its-incremental-state.md), [the query-spine record's disposition in the research index](docs/research/README.md#current-records), [retained-state soak of 2026-10-03](benchmarks/editor-retention/RESULTS.md); [declared limits and local qualification](docs/research/compiler-budgets-2026-09-06.md) | Per-input budgets, cancellation hooks for service queries, memory ceilings in stress CI, and deterministic budget-exceeded diagnostics across nesting, generics, candidate sets, imports, literals, marks, framing, and resolver graphs. Declared work, storage, diagnostic and answer limits with typed refusal and cancellation are implemented through the application-owned paths for lexing, parsing, lowering, analysis, checking, formatting and editor queries; the parser and trait solver blowups the budget exposed are repaired; the language server cancels withdrawn requests; a generated-corpus property pins exact typed refusal, deterministic accounting and clean cancellation; and validated frontend controls select limits on check, fmt, fix, serve, LSP and both MCP eras. Completed and partially completed whole-program checker results use producer-side admission for their shells and nested owners before fallible construction, transfer and publication steps. A request-owned `Checked` graph is exposed only through a temporary wrapper after its complete field walk is prepaid; REPL compilation applies the same rule to its module collection and fallibly owns generated text until retirement or transfer. Formatter results admit nonempty returned text before rendering and unstable-diagnostic shells, slots and nested owners before construction. Request-scoped query answers and active request-error messages retire after response preparation and before publication, while ordinary public results, including public formatting text, transfer to the application. CLI request owners prepare human, JSON, or SARIF failures, retire active controlled messages or recoverable load failures, and seal once; stopped compiler errors remain sticky. LSP notification and temporary-reply carriers borrow while preparing output, retire all active or omitted owners, and seal once. While a request remains active, recoverable compiler load failures normally retire their admitted aggregate, path, and message on the service/query publication boundary; semantic rename rejections normally retire their admitted aggregate and message while they are converted to controlled request text. A stop on either recoverable path uses prepaid abnormal destruction. Other compiler-originated query errors preserve their sticky stop. Field-by-field exact and one-under limits plus ordinary failure, cancellation and panic are tested. Inputs, phase and check results, session versions and final database destruction retire owner by owner through the compiler-owned spine's records since Salsa's removal on 2026-10-03 ([implementation record](docs/research/compiler-owned-spine-2026-10-02.md)); a process memory ceiling does not replace that owner-by-owner contract. The Linux runner exercises a wide import/call graph, bounded inferred-type growth and declared budget refusal twice under one `RLIMIT_AS` ceiling, while G-025 adds the compiler-budget target to its matrix. The local memory result is `pass` at `e912df1` and `d44141f`, and the compiler-budget fuzz target passed the source-bound qualification of 2026-09-13 and the nightly job of 2026-09-17 ([declaration](docs/research/milestone-declarations-2026-09-22.md)); hosted memory and fuzz qualification are out of scope by that decision. Holds when the remaining Salsa lifecycle contract is implemented, one frontend profile control exists on the CLI, the LSP and MCP, a nightly memory-ceiling job runs on the CI-equivalent runner, which is the WSL Linux runner with the pinned toolchain since hosted runners are out of scope by the owner's decision of 2026-09-18, the fuzzed diagnostic matrix is delivered as G-025's budget target, and retained state plateaus: a retention benchmark over the public session and editor paths shows no positive slope in live bytes or owner counts against historical operation count while the live project size is fixed, across alternating edits, prepared-and-discarded candidates, budget-exceeded edits, cancelled edits, file cycling and buffer open/close |
| G-025 | held | Fuzzing is a permanent matrix over lexer, parser, formatter, lowering, checker, rollback, linearity, effects, packages, bytecode, backends, capability scopes, bindings, and migrations | G-020, G-021 | [permanent fuzzing matrix](docs/research/fuzzing-matrix-2026-09-10.md) | Seven fixed AFL targets cover lexer reconstruction, parser recovery, formatter idempotence, checker rollback, bytecode canonicality, backend agreement and compiler-budget outcomes. Each has deterministic two-pass seed replay, a content-addressed corpus and regression staging. The runner emits one exact `cargo afl cmin` command per target and a `cargo afl tmin` command only for each retained finding. The source-bound local qualification and a 300-second campaign at one pinned revision on 2026-09-13 executed `cmin` for every target, kept every tracked seed and saved no crash or hang, so no reduction or promotion was due ([record](docs/research/fuzzing-matrix-2026-09-10.md)). Holds when every target has a retained corpus-minimization run; every distinct crash, hang or invariant failure is deterministically reproduced, reduced and promoted to `fuzz/regressions/<target>/`, or the qualification records that none occurred; the source-bound qualification and the CI-equivalent per-target jobs pass at a pinned revision, where the CI-equivalent runner is the WSL Linux runner with the pinned toolchain, hosted runners being out of scope by the owner's decision of 2026-09-18; and the owner declares it held. Held on 2026-09-22 at `d44141f`, on the seven nightly per-target jobs of 2026-09-17 and the source-bound qualification of 2026-09-13 ([declaration](docs/research/milestone-declarations-2026-09-22.md)); no hosted runner has executed the matrix, which the declaration records as a limitation. Sanitizer evidence remains G-026's |
| G-026 | open | The unsafe runtime TCB is a security-critical subsystem: optimized RC stays, and allocator, reuse, and deferred-drop code carry expanded Miri, sanitizers, fault injection, and randomized histories | none | [scoped Miri, sanitizers and allocator fault injection](docs/research/runtime-tcb-sanitizers-2026-09-22.md); [native heap paths under Miri and AddressSanitizer](docs/research/native-heap-paths-2026-10-02.md) | No known UB; every unsafe block names its invariant and has a focused test; release claims link tool logs to a source SHA. Holds when every `unsafe` block names its invariant under a structural test, which is the workspace-denied `clippy::undocumented_unsafe_blocks` lint that every member crate inherits and CI Clippy enforces (decided 2026-09-14), Miri covers the native heap paths Cranelift does not need, one AddressSanitizer run on Linux is retained, and allocator fault-injection tests exist |
| G-027 | held | Call depth is a declared per-task execution budget; native calls preserve logical admission through guest frames or trampolines | G-020 | [ADR-0137](docs/decisions/0137-call-depth-is-a-declared-execution-budget.md) | Per-task budgets, typed host/CLI outcomes, replay profiles and native continuations implemented; [scoped controls, the portable countdown and combined Rust gate](docs/research/guest-depth-runtime-2026-09-05.md) pass on Windows. The [fourteen-case plan](docs/research/guest-depth-budget-2026-09-05.md#acceptance-plan) has independent-reference and transition controls; feature/MSRV/target, fresh CLI and local package checks pass; final integration landed in `583a4a2` and `98ac661` on the local Windows GNU and Linux gates ([declaration](docs/research/milestone-declarations-2026-09-06.md)), with hosted platform qualification a recorded limitation |
| G-028 | open | A compiler scalability gate at 10K to 1M generated lines: cold check, warm no-op, edits, rename, completion, holes, formatting, cancellation, concurrent clients, memory, latency | G-020, G-021 | [retained scale measurements](benchmarks/scale/RESULTS.md) | Retained measurements and two published tiers in [benchmarks/scale/README.md](benchmarks/scale/README.md#thresholds). Tier A at 100K lines is this row's acceptance and the surface batch's door: cold open under 5 s, no-op edit under 10 ms, one-token edit under 1 s, hover under 10 ms, completion and rename under 5 s, cancellation answered under 5 ms; the 2026-09-06 record meets it. Tier B at 1M lines (one-token edit under 1 s, completion under 2 s, memory and concurrent clients measured) gates the Foundation Baseline, not this row, and funds finer checker invalidation and the type interning ADR-0121 names. Measured 2026-09-06: cold checking is linear, a no-op edit is free, cancellation answers within a millisecond, and a one-token edit, completion or rename re-checks the whole program. Finer invalidation is the semantic decomposition in [design/compiler-architecture.md](docs/design/compiler-architecture.md#the-checker-boundary-and-its-decomposition): stable definition identities, outline queries, immutable body results with explicit summary dependencies, strongly connected components for recursive analyses, ADR-0121's interning, and publication through the existing transaction, budgets and cancellation, not a cache around the whole-program checker. Its acceptance (decided 2026-09-07) distinguishes seven edits, observable through `Session::query_counts`, result identities and comparison of diagnostics and summaries with a fresh batch check: an implementation-only edit that leaves external summaries unchanged re-checks only its body; a changed exported type re-checks its consumers; a changed capture, effect, cleanup or suspension summary with an unchanged return type re-checks its consumers; mutually recursive definitions invalidate as one component whose changed summary then propagates to the component's dependents; an import-graph change rebuilds the affected session; cancellation and budget refusal during candidate preparation leave the previous complete revision published; repeated edits and several clients reuse unrelated bodies. Reuse must agree with a fresh batch check before it is minimal. Irregular project shapes, peak resident memory, concurrent clients and observed latency distributions are retained in the [final integrated matrix](benchmarks/scale/RESULTS.md#2026-10-09-final-integrated-compiler-matrix). No new thresholds are declared for those measurements |
| G-029 | open | A whole-language cost model covers assignment, passing, sends, transfer, slicing, strings, hashing, maps, spawn, actors, suspension, cleanup, attenuation, foreign calls, and fallback | G-051, G-052 | none yet | Docs separate semantic complexity from optimization; the profiler and `explain-memory` expose dynamic cliffs |
| G-030 | open | A semantic-predictability study: experienced programmers predict calls, copies, moves, suspension, cleanup, authority, and UFCS resolution on unfamiliar snippets | G-055 | none yet | Six independent experienced programmers predict behavior on 16 unfamiliar snippets with fixed executable answer keys, first from source and then with normal tools; record calls, copies/moves, effects, suspension, cancellation, cleanup and transfer, confidence, reasoning and disagreements. Two independently repeated material misconceptions, or one reproducible unsafe conclusion surviving normal tooling, require a documented repair and follow-up before sign-off; prefer simpler defaults, diagnostics and hover, with semantic changes following the ADR process |
| G-031 | open | A prefix-typability query answers whether a truncated buffer can still extend to a well-typed program, incrementally on the query spine, and is served through `serve`, MCP and the LSP completion context beside `expectedType`, `holes`, `fits` and `contextFor` | G-021, G-028 (hold) | [ADR-0023](docs/decisions/0023-theory-first.md) §5, [ADR-0029](docs/decisions/0029-marked-core.md) | One witness-based contract (decided 2026-09-07, restated the same day). The prefix is the queried buffer's bytes up to the query position and is immutable; a completion may only append a suffix after it; every other source, the import graph and the session revision are fixed for the answer and named by it. The admitted fragment is a position inside a function or `test` body after a complete item header, in a module whose imports resolve, analyzed under the declared compiler profile; a position outside the fragment answers unknown with that reason. Three verdicts, each with required evidence: possible carries a completion witness, a suffix that appended to the unchanged prefix yields a program the batch checker accepts with no diagnostics under the fixed inputs and revision, containing no `???`, no other recovery construct and no mark, so a completion that checks only through holes or marks is not a witness, and a witness establishes typability alone, never termination, useful behavior or the programmer's intent; impossible carries a sound negative argument that no permitted suffix exists within the stated scope, such as a diagnostic entirely inside the prefix that no suffix can repair under the fixed inputs, and exhausting a bounded search is never that argument; unknown is the answer when neither is established. A recovery mark in the prefix proves neither verdict by itself, and an incomplete parse may still have a witness. Operation failures are not verdicts: `compiler-budget-exceeded`, `compiler-cancelled`, `compiler-allocation-failed` and `compiler-invalidated` keep their typed compiler-operation outcome, a client that presents one as unknown carries the reason with it, and no verdict is manufactured after a refusal. Retained cases are required in all four classes, positive prefixes with their witnesses, negative prefixes with their arguments, unknown prefixes with the limit they met, and refused operations with their typed outcome, so an implementation that answers unknown everywhere fails the positive and negative cases. Performance and rollback: on the scale corpus at 10K and 100K lines the answer arrives within twice the between-token `expectedType` latency, and the query survives the G-021 rollback comparison; a truncated rehearsal module and the typed-hole site fixture are the retained programs. Every answer names the revision and scope it holds for; a completion prepared against a revision the session has moved past is refused as stale under the rule ADR-0102's prepared candidates and `wzi fix`'s stale-source refusal already follow, never merged. This row also owns the revision-bound context fields the architecture page names: `contextFor` gains, per position, the capture provenance of the authority in scope, the cleanup obligations of the bindings in scope, the ownership state of each resource binding as the linear and exclusivity checkers already track it for the enclosing function (live, moved, or borrowed through `inout`), and whether suspension is admissible there, each with an explicit unknown state where a mark or a refused budget leaves it incomplete; they answer through the existing catalogue and publication path, agree with the function-level summary spine and the linear checker on the two retained programs, and report unknown rather than omitting a field. Decoder integration, token masking and generation-time inference loops stay outside this row under ADR-0029, and their deferral defers nothing here |
| G-040 | open | Two-phase `inout` evaluation: callee and ordinary arguments left to right, then exclusive access, overlap validation, and the call | G-020, G-021, G-046 (hold) | [ADR-0136](docs/decisions/0136-six-ergonomic-changes-close-the-syntax-faucet.md) | `xs.push(xs.len())` compiles; overlapping `inout` arguments, escaping projections, and reads after a take stay rejected; tests at every layer including panic and cancellation mid-argument |
| G-041 | open | Import aliases are optional: `import std.fs` binds `fs`; `as` stays for renames; collisions are errors | G-020, G-021, G-046 (hold) | [ADR-0136](docs/decisions/0136-six-ergonomic-changes-close-the-syntax-faucet.md) | Rename, hover, completion, module-file rename, case checks, collisions, CRLF and EOF cases, rejected-import recovery; `wzi fix` removes a redundant alias |
| G-042 | open | `if let` and `while let` bind on a refutable pattern; the expression is evaluated once and `match` stays the exhaustive construct | G-020, G-021, G-046 (hold) | [ADR-0136](docs/decisions/0136-six-ergonomic-changes-close-the-syntax-faucet.md) | `Option`, `Result`, payloads, refutable resource patterns, loop control, cleanup, cancellation, and formatter tests |
| G-043 | open | Enum variants carry positional or labeled payloads, never both in one variant, with the same labels in construction and patterns | G-020, G-021, G-046 (hold) | [ADR-0136](docs/decisions/0136-six-ergonomic-changes-close-the-syntax-faucet.md) | Constructor values, direct calls, stored constructor types, exhaustiveness, shorthand, docs, rename, serialization and interface interactions |
| G-044 | open | Struct updates use `Type(..base, field: replacement)`: base first and once, replacements left to right, one constructor layout; specified and awaiting implementation | G-020, G-021, G-046 (hold) | [ADR-0136](docs/decisions/0136-six-ergonomic-changes-close-the-syntax-faucet.md), [ADR-0156](docs/decisions/0156-struct-updates-start-with-the-base.md) | Generic structs, resources and partial moves, opaque types, default labels, nested updates, COW behavior, and name collisions |
| G-045 | open | Ordering chains of `<`, `<=`, `>`, `>=` evaluate each operand once and short-circuit left to right | G-020, G-021, G-046 (hold) | [ADR-0136](docs/decisions/0136-six-ergonomic-changes-close-the-syntax-faucet.md) | Side-effecting middle operands, `Int` and `Float`, `Ord` generics, direction and type diagnostics, formatter precedence |
| G-046 | open | Named `interface` declarations with explicit `conform`; requirements and implementations are ordinary UFCS functions; one conformance per pair per package graph; requirements may carry authority ceilings | G-020, G-021, G-022, G-023 (hold), G-024 (hold), G-025 (hold), G-026 (hold), G-027 (hold), G-028 (hold) | [ADR-0133](docs/decisions/0133-an-interface-is-conformed-to-explicitly.md) | Eight crucibles: serializer and decoder, logger sink, database driver, iterator, error conversion, HTTP middleware, mock implementation, conditional generic conformance |
| G-047 | open | Stored and returned function types carry effect rows; parameter callbacks stay capture-polymorphic; a bare stored `fn` is authority-free unless a row is written or inferred | G-020, G-021, G-046 (hold) | [ADR-0037](docs/decisions/0037-surface-forks.md) §4 | Current routers, middleware, stored callbacks, inclusion subtyping, unknown facets and serialization refusal qualify this row. Actual package interfaces and native callbacks extend its acceptance at G-073/G-074 and G-077 under the [delivery mapping](#later-stages-of-m1-obligations). The model is bounded and rank-1 under ADR-0037 §4 (decided 2026-09-07): it settles storage in fields and generic containers, returned closures, substitution and generic instantiation, joins between alternative callables, row inclusion and variance, public interface compatibility, the authority a callable retains by capture kept apart from the authority its invocation may exercise, cleanup obligations and resource restrictions, conservative recovery for holes and unresolved calls, and the summaries later native callbacks and package boundaries consume; parameter callbacks stay capture-polymorphic and a bare stored `fn` stays authority-free unless a row is written or inferred, with tools labeling the position-dependent rule. Paired programs are the acceptance: the same effectful operation stays rejected through two layers of generic storage, an alias, a returned closure and a module boundary, and the safe version passes through the same layers without adding unrelated authority to any signature; capture research (Capless, `cited`) is evidence for the obligations, not a type system to adopt |
| G-048 | open | `Int8` to `Int128` and `Uint8` to `Uint128` with `Int` as `Int64` and `Byte` as `Uint8`; trapping arithmetic, explicit checked conversions, wrapping and saturating families, and `& \| ^ ~ << >>` in the grammar | G-020, G-021, G-046 (hold) | [ADR-0134](docs/decisions/0134-systems-numerics-and-bytes-are-ordinary-types.md), [ADR-0157](docs/decisions/0157-numeric-domains-preserve-their-values.md) | Every boundary value on constant evaluation, tree walker, VM, native and admitted portable artifacts; endianness, formatting, hashing and generics. Exact native C ABI layout and Wasm canonical integration remain G-077/G-078 under the [delivery mapping](#later-stages-of-m1-obligations) |
| G-049 | open | `Bytes` is a first-class value type: contiguous, O(1) slicing, COW mutation, explicit UTF-8 conversion, endian APIs, bulk I/O, call-bounded native views; indexing yields `Byte` | G-020, G-021, G-046 (hold) | [ADR-0134](docs/decisions/0134-systems-numerics-and-bytes-are-ordinary-types.md) | Current file and supported network I/O, large slices, COW and retained-backing observability, task sends and explicit UTF-8 conversion; no admitted systems API uses `List<Int>` as bytes. zstd, SQLite blobs, call-bounded native views and canonical ABI integration qualify with G-077/G-078 under the [delivery mapping](#later-stages-of-m1-obligations) |
| G-050 | open | `Float32` and `Float64` expose raw IEEE behavior beside finite `Float` | G-020, G-021, G-046 (hold) | [ADR-0134](docs/decisions/0134-systems-numerics-and-bytes-are-ordinary-types.md) | Explicit conversions, total-order helpers, hashing rules, serialization, NaN payloads where promised, backend bit equality |
| G-051 | open | A compiler-derived `Transfer` property replaces the blanket `T: Data` crossing rule: `Data` copies, transferable resources move, task-bound resources are rejected, capabilities delegate or move; native resources are task-bound by default | G-020, G-021, G-046 (hold) | [ADR-0132](docs/decisions/0132-a-resource-may-move-between-tasks-atomically.md) | Current admitted resources, aggregates, cancellation races, task results, channel buffers and cycle attempts qualify this row, checked against an independent ownership-transition model that imports no runtime code and names the four states a value passes through, sender-owned, in flight, receiver-owned and retired; G-092 is the exhaustive half of the same corpus. Scoped capability delegation and newly admitted socket, transaction and foreign-resource handoffs extend acceptance at G-070/G-077/G-078 under the [delivery mapping](#later-stages-of-m1-obligations) |
| G-052 | open | Task sends are value-semantic and copy costs are visible: unique last-use storage moves, otherwise a copy, and semantics never depend on which | G-020, G-021, G-046 (hold) | [ADR-0132](docs/decisions/0132-a-resource-may-move-between-tasks-atomically.md) | Aliased and unique twins give identical values and different cost reports; a lint names potentially large sends; counters separate move, copy, and promote |
| G-053 | open | `declared` and `inferred` stay separate fields in compiler APIs, manifests, docs, and diffs; widening a ceiling breaks an interface, newly exercising headroom is an audit event | G-020, G-021 | [ADR-0080](docs/decisions/0080-uses-projects-nominal-captures.md) | Current compiler and tooling producers distinguish no change, inferred increase within the ceiling, inferred decrease and ceiling expansion. Actual package updates and manifests consume those same facts at G-073/G-074/G-076 under the [delivery mapping](#later-stages-of-m1-obligations) |
| G-054 | open | No `async`, `await`, or `nosuspend`; suspension, cancellation points, queue waits, and native dirty calls are visible in hover, trace, and profiler; non-suspending predicates are compiler-checked, not written | G-020, G-021 | [ADR-0005](docs/decisions/0005-colorless-concurrency.md) | A latency-path review answers whether control leaves a point without changing source |
| G-055 | open | The syntax faucet closes after D17: no `and`/`or`/`not`, block comments, labeled breaks, loop values, glob imports, general operators, raw-pointer syntax, annotations, or alternate spellings before the baseline | G-020, G-021, G-040, G-041, G-042, G-043, G-044, G-045 | [ADR-0136](docs/decisions/0136-six-ergonomic-changes-close-the-syntax-faucet.md) | Every exception needs a superseding owner decision and an accepted program |
| G-056 | open | Library and interface gaps close before grammar grows: grouped-map update, entry APIs, deque drains, heap discoverability, iterator interfaces, ranges, builders, graph algorithms, discard ergonomics | G-020, G-021, G-046 (hold) | none yet | A curated majority of LeetCode 150 has idiomatic, complexity-appropriate solutions scored on lines, readability, allocations, and diagnostics against Go, Rust, and Python |
| G-057 | open | One standard conversion interface is used by `try` when `E` must become `E2`; no compiler-only list of error types | G-020, G-021, G-046 (hold) | [ADR-0133](docs/decisions/0133-an-interface-is-conformed-to-explicitly.md) | Local and package-defined errors, ambiguous conversions, the authority-free requirement, and diagnostic quality |
| G-058 | open | `wzi test` reports coverage of the program under test: execution and branch coverage keyed by bytecode site and mapped back to source spans, then semantic failure-path coverage over the compiler's own catalogue of failure sites, and a deterministic single-fault matrix driven by the existing `SimulationDriver` | G-020, G-021, G-027 | none yet | Coverage on and off produce identical test selection, output, failure behavior and scheduling; reported statements and branches come from bytecode sites and spans, never from line visitation; `--json` is structured data; the failure catalogue covers `try` propagation, panic and assertion, host `Err`, cleanup, cleanup failure, cancellation points, resource-limit failure and child-task failure, and the report names unexercised sites; `--fault-matrix` injects one failure at one reachable host occurrence at a time under a recorded seed, replays identically, and surfaces uncovered host failures, skipped cleanup, nondeterministic failure behavior and state published after an operation that should have failed; any backend without coverage is stated, never silently reported as zero |
| G-080 | held | Prior security fixes are regression gates: root and symlink confinement, secure versus deterministic randomness, trace redaction, bounded protocol input, formatter bounds, authority laundering, allocator invariants | none | none yet | Every F-01 to F-17 finding in the [audit ledger](docs/research/security-audit-ledger-2026-09-04.md) maps to a commit and test or stays an open ledger item pointing at its row: every row is Fixed with a regression gate, Recorded with its governing boundary, or Open pointing at its row ([declaration](docs/research/milestone-declarations-2026-09-06.md)) |
| G-091 | held | One unified failure-domain table: sixteen failure rows against what dies, cleanup, payload, replay, and catch, convert, or restart rights | none | [ADR-0130](docs/decisions/0130-a-bug-kills-a-fault-domain-and-a-supervisor-reports-it.md) | The table in [docs/design/interactions.md](docs/design/interactions.md) is normative; no subsystem invents a third meaning of failure, with its sixteen rows pinned by `crates/wizc/tests/program.rs` ([declaration](docs/research/milestone-declarations-2026-09-06.md)) |
| G-092 | open | Ownership transfer is cancellation-atomic: at every handoff exactly one side owns the value, and cancellation, panic, close, supervisor failure, or retirement cannot duplicate or lose it | G-051 | [ADR-0132](docs/decisions/0132-a-resource-may-move-between-tasks-atomically.md) | Exhaustive model tests across rendezvous and buffered channels, spawn arguments and results, mailboxes, and native resources: at every transition of the four-state model, under cancellation, rejection, channel closure, panic, task-result abandonment and cleanup, exactly one owner holds the value and its resource obligation is discharged exactly once; eventual delivery is not the property, copied data, moved resources and delegated capabilities keep their distinct modes, and no endpoint or session-type surface returns |
| G-110 | open | Four permanent crucibles judge every feature: the algorithm corpus, a package and interop application, a backend artifact store, and the compiler itself | none | none yet | Every identity claim has at least one real program pressing on it; toy snippets supplement, never replace |
| G-120 | open | Core is extended before each semantic feature ships: numerics, `Bytes`, interfaces, effect rows, two-phase `inout`, conditional patterns, transfer, supervision, attenuation, foreign evidence, actors, graph handles | none | [ADR-0085](docs/decisions/0085-the-core-gate-is-an-executable-relation.md) | Every lowered construct has total elaboration, rules, fixtures, and index coverage before it enters an accepted corpus |
| G-122 | held | The cross-feature interaction matrix is created in M0 and maintained from M1 on across the eight mandatory intersections | none | none yet; the matrix is [docs/design/interactions.md](docs/design/interactions.md) | Each cell is prevention, defined behavior, explicit trust boundary, or impossible; no blank cell for a shipping feature, with all eight cells classified and pinned ([declaration](docs/research/milestone-declarations-2026-09-06.md)) |
| G-135 | open | Concurrent work is partitioned by lane: a roadmap row carries a status, a lane owns disjoint repository paths and the ready rows it is working, and a shared surface has one holder at a time | none | [ADR-0144](docs/decisions/0144-concurrent-work-is-partitioned-by-lane.md) | `crates/wizc/tests/records.rs` holds every milestone row to six fields and the closed `held`/`open` vocabulary the program map defines, refuses a held row whose Acceptance links no declaration record, and refuses a held row that depends on one that is not held; `python scripts/lanes.py --check` holds [docs/lanes.md](docs/lanes.md) to pairwise-disjoint lane paths, no lane on a reserved path, one holder per shared surface serving a row that holder is working, no assigned row that is held or blocked, and every ready row assigned to exactly one lane or parked with a reason; both carry negative controls and run in CI |

#### M1 delivery stages

These stages map the completion plan approved on 2026-10-10 to existing acceptance.
They do not change a row's start prerequisites or substitute for its owner declaration.
The prerequisites below govern the stage's exit; work inside a stage follows the row's
start dependencies. The integrator assembles evidence and coordinates independent review;
the owner alone declares rows or M1 held. No stage is qualified by this table's existence.

| Stage | Delivers | Rows and implementation owner | Requires for exit | Observable exit and evidence |
| --- | --- | --- | --- | --- |
| M1-S1 | Foundation qualification and explicit interfaces | G-020 through G-028 and G-046; semantics owns compiler state, execution owns runtime references, source owns crucible programs | G-020, G-021, G-022, G-023, G-024, G-025, G-026, G-027, G-028, G-046 | Current-source invariants, wrong-transform controls, budget/cancellation/publication checks, unsafe-path coverage, eight interface crucibles with backend attribution and applicable unattended reports; Tier A keeps its thresholds, Tier B remains M3; eligible owner batch declarations |
| M1-S2 | Exact numerics, raw floats and Bytes on current execution paths | G-048, G-049, G-050; source owns literals, semantics owns domains, execution owns representations | M1-S1 | Independent boundaries, signed minima/unsigned maxima, explicit conversion errors, overflow families, endian and bit operations, raw transport/arithmetic distinction, O(1) slices and COW twins, byte I/O, costs and closed artifact versions; tests span constants and every admitted backend |
| M1-S3 | Callable rows, all six D17 forms, derived JSON and error conversion | G-040 through G-047, G-057 and ADR-0027; source owns syntax/library source, semantics owns checked contracts, execution owns lowering and cleanup | M1-S1, M1-S2 | Paired callable programs through two generic layers and a module boundary; six-form corpus and formatter reconciliation; ordinary std.json with consumed standard-source registry and checked private codecs; recursive/generic, wide/byte/optional JSON; coherent authority-free ConvertsTo on Err only; integrated serializer, middleware and AST-transform programs |
| M1-S4 | Atomic current-task transfer and visible value costs | G-051, G-052 and M1 stages of G-029/G-092; semantics owns classification, execution owns handoffs and observations | M1-S1, M1-S2 | Independent sender-owned/in-flight/receiver-owned/retired model; rendezvous, buffers, spawn arguments/results and abandonment under cancellation, panic, rejection, closure and cleanup; exactly one resource owner and exactly-once cleanup; unique/aliased twins have equal values and correctly distinct move/copy/promote reports |
| M1-S5 | Position-sensitive queries and consistent developer explanations | G-031, G-053, G-054, G-058; semantics owns producers/frontends, execution owns coverage/fault evidence | G-028, G-027 | Prefix possible carries a clean append-only witness, impossible names a sound admitted rule, unknown names a reason; exact input/revision/profile identity and typed stops; context includes ownership/cleanup/authority/suspension; one catalogue serves tools and paired 10K/100K latency qualifies; four authority transitions; source-linked quantum, park/wake, cancellation and current host-callback observations with bounded trace/profiler reports and explicit backend/completeness limits; guest fault rendering, deterministic replay and publication twins with explicit unassessed results |
| M1-S6 | Algorithm, compiler and backend-shaped programs plus the reader study | G-030, G-056 and M1 stage of G-110; source owns programs, integrator assembles independent reviews and study results | M1-S2, M1-S3, M1-S4, M1-S5, G-055 | All 150 algorithm dispositions refreshed, at least 76 faithful complexity-appropriate solutions independently reviewed with equivalent Go/Rust/Python programs and size/readability/allocation/diagnostic/correctness evidence; compiler rehearsal and failure-injected backend artifact program; six independent experienced readers, 16 unfamiliar snippets, fixed executable keys, source then tools, recorded reasoning/confidence and required repair/follow-up |
| M1-S7 | Core, interaction and documentation closure for every shipped feature | M1 stage of G-120 and G-122; integrator coordinates each representation owner | M1-S2, M1-S3, M1-S4, M1-S5 | Core rules, total elaboration, fixtures and index coverage precede each feature's accepted-corpus admission; interaction cells and canonical spec/design pages agree; runnable examples, documentation tests, generated references and site checks pass |
| M1-S8 | Reviewable M1 declaration packet | G-055, G-135 and the M1 gate; integrator assembles, independent reviewers review, owner declares | M1-S1, M1-S2, M1-S3, M1-S4, M1-S5, M1-S6, M1-S7, G-055, G-135 | Clean revision and pinned toolchain; clause-to-implementation/test/evidence mapping; immutable contracts/digests and cumulative scope reviews; applicable merge/unattended manifests, backend attribution and limitations; completed study and reconciled law; proposed batch declarations. Missing human or qualification evidence keeps sign-off pending |

Each implementation task binds its original base, exact paths, observable acceptance and
owner-recorded contract digest outside its candidate. Separate worktrees, branches and
build directories preserve one writer for AST, semantic types, bytecode and runtime values.
Producer changes integrate before dependent consumers. Source, semantics and execution
rotate independent reviews; quiet-host measurements run apart from concurrent builds.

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
Still unbuilt above the root: attenuation (`caps.fs.read_only(path)`),
capability-taking standard-library operations, and the *scoped* grant
([docs/design/authority.md](docs/design/authority.md)). Portable bytecode v1 refuses the
capability entry; `fn main()` and the v0.1/v0.2 corpus stay ambient. A conventional host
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
capabilities, and may be simulated with replacement capabilities. Today that backend is
not started. CI compiles `wizc` for `wasm32-unknown-unknown` with warnings denied, so
target-specific dead code is caught as it appears and the backend has a clean place to
start; that is a compile target, not a backend: nothing emits or executes Wasm, and the
executable Wasm smoke row of the memory gate is still outstanding
([benchmarks/memory/README.md](benchmarks/memory/README.md)). Beside it, the native C-ABI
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

The [Foundation acceptance mapping](docs/research/consumer-foundation-handoff-2026-09-05.md)
indexes every Courier WC and Conclave WZ identifier under existing rows and preserves the
trusted-core and ordinary-library split. Charter's linked plan owns its requirements;
the dated mapping is not a Charter acceptance record. These projects add no fifth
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
| M2-S5 | The joint integration witness: the end-to-end attenuation program, in which a third-party package receives a deliberately narrowed capability, stores a callback that captures it, runs under a scope in open mode and again in restricted mode, performs the operations the grant permits, is refused outside it (FD-11), keeps every capability and resource with exactly one cleanup owner through cancellation and cleanup, never inherits authority its caller holds but did not hand it, and names per operation whether a language check, host enforcement, component isolation, trusted native code or an unsupported boundary stops it; the preview service minting and verifying its session token through `std.secrets` and nothing else, inside a supervised domain; the package and interop crucible of G-110 with real dependencies, a sandboxed plugin, a native C-ABI library, a Wasm component and locked provenance; and the promotion of `examples/future/capabilities.wzi` into the running corpus under ADR-0039 | The M2 gate | M2-S4, G-071, G-073, G-074, G-075, G-076, G-077, G-078, G-079, G-090 | The M2 exit gate; it holds no row by itself |

| ID | Status | Decision | Depends on | Record | Acceptance |
| --- | --- | --- | --- | --- | --- |
| G-070 | open | Capability-taking standard-library primitives and ordinary attenuation from the root `Caps` over filesystem, network, environment, clocks, randomness, processes, and target handles | G-072 | [ADR-0009](docs/decisions/0009-layered-authority.md) | Delivered in two stages of the [M2 delivery stages](#m2-delivery-stages) (corrected 2026-09-07): M2-S2, the capability substrate over filesystem, environment, clocks, randomness, processes and target handles, with possession, delegation, attenuation, capture, task transfer, cleanup, simulation and replay and denied operations, owned process, pipe and private-channel primitives that preserve scheduler progress, partial I/O and cancellation, and no path from an absent capability to an effect; and M2-S4, networking, with owned socket primitives under the same progress, partial I/O and cancellation rules, admitted only after stage M2-S3 has delivered `Secret`, `std.secrets` and `std.crypto`, so no socket, listener or HTTP surface ships before them and the first session token cannot be drawn from `std.random` or an improvised digest. The row holds when both stages hold. The package-level end-to-end program that walks a narrowed grant from a third-party package to the primitive is the M2-S5 witness, not this row's acceptance, and it is what promotes `examples/future/capabilities.wzi` into the running corpus under ADR-0039 |
| G-071 | open | Three conventional-host modes: open by default, audit, and restricted; no prompt for ordinary `wzi run`; CI never prompts; Wizard's OS may have no open mode | G-072 | [ADR-0129](docs/decisions/0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md) | CLI, REPL, test, package examples, policy files, and help text agree |
| G-072 | open | A capability-runtime threat model is completed before attenuation lands: confused deputies, over-delegation, closure capture, revocation, path and symlink races, DNS rebinding, serialization, transfer, component imports, native escape, cleanup after cancellation | G-047 (hold), G-051 (hold) | [threat model](docs/research/capability-runtime-threat-model-2026-10-07.md) and [paired fixture contracts](docs/research/capability-runtime-adversarial-fixtures-2026-10-07.md); current controls tested, future boundaries specified | Adversarial fixtures and a retained document map every threat to prevention, detection, explicit trust, or unsupported status, including external-child authority, qualified process/root identity, private secret/peer channels and revocation; language checks stay distinct from OS enforcement |
| G-073 | open | A reproducible package model: manifest, deterministic resolver, exact lock graph, source identity, feature and target resolution, yanks, ownership transfer, offline mode, path dependencies, confusion defense, cache identity | G-072 | none yet | Clean-machine and offline rebuilds, resolver fuzzing, malicious graph cases, stable lock diffs, and the same graph on every supported host; a pinned standalone language package runs without Rust, with executed-program identity bound to its declared source/toolchain/build inputs. `wzi.toml` returns in this row and only here: its parser, strict schema validation that rejects an unknown field, the consumers that read it, its tests, and `wzi new` generating it land in one slice, because a manifest nothing parses is inert configuration |
| G-074 | open | Package and authority diffs inform without forcing open-mode approval; runtime expansion warns by default and policy may deny; code that runs during build needs explicit recorded trust | G-053, G-072 | [ADR-0129](docs/decisions/0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md) | Policies `allow`, `warn`, and `deny`; noninteractive CI; transitive attribution |
| G-075 | open | Build plugins declare inputs, outputs, environment, tools, network, native compiler access, and determinism class, and run in a capability-restricted sandbox; no lifecycle shell scripts | G-072, G-073 | [ADR-0129](docs/decisions/0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md) | Schema generation, binding generation, and one native library build; undeclared read, write, network, or clock access is denied and diagnosed |
| G-076 | open | Package security beyond authority deltas: checksums, signatures, provenance, compromise response, typosquatting, namespace transfer, mirrors, and malicious updates whose authority set does not change | G-072, G-073 | [ADR-0129](docs/decisions/0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md) | Threat model and incident drills; the lockfile records evidence class and exact artifacts; policy can require source builds or approved provenance |
| G-077 | open | A generated, trusted native C-ABI boundary from a declarative binding contract covering convention, layout, ownership, transfer, borrow duration, bounds, nullability, callbacks, blocking, affinity, errors, cleanup, and trust class | G-048, G-049, G-072 | [ADR-0128](docs/decisions/0128-there-are-two-foreign-boundaries.md) | SQLite, zstd or an equivalent buffer-heavy library, one callback-heavy API, and C calling a Wizzy export |
| G-078 | open | Wasm components stay the isolated boundary: explicit imports and capabilities only, canonical value and resource types, simulation with replacement capabilities | G-049, G-072 | [ADR-0128](docs/decisions/0128-there-are-two-foreign-boundaries.md) | One untrusted plugin denied filesystem and network authority, one resource round-trip, one trap contained, and API parity with the native boundary |
| G-079 | open | Foreign-boundary evidence classes `proved`, `trusted-native`, `opaque-native`, and `component-enforced` surface in queries, `wzi capabilities`, manifests, the lockfile, docs, audit mode, and diagnostics | G-072, G-077, G-078 | [ADR-0128](docs/decisions/0128-there-are-two-foreign-boundaries.md) | A reader sees exactly where type, authority, simulation, memory isolation, and crash containment stop |
| G-081 | open | Boring host and data semantics: non-UTF-8 and Windows paths, symlinks, case, line endings, encodings, monotonic and wall time, signals, process lifecycle, endianness, stable serialization and hashing, error mapping; and the user-facing file surface is an owned, bounded, handle-based stream, not whole-file reads only | none | none yet | A target matrix with differential host fixtures covers exact argv/cwd/replacement environment, child/descendant lifetime and identity, signals, live byte streams and timers, opened-handle paths/metadata, private creation, locks, append/partial writes, file/directory sync, replacement, removal and mkdir; ordinary-library JSON/framing, HTTP, dates and digest/MAC have bounded conformance; failures, uncertainty and unsupported fault models stay explicit; Wizard's OS has no assumed ambient root, environment or wall clock. A linear `File` resource opened, read with a caller-bounded maximum, written with explicit partial writes and structurally closed exactly once carries the streaming half, with normal return, failing `try`, panic, cancellation, resource limit and termination all closing a live handle; a large-file crucible transforms an input far larger than memory in fixed chunks, verifies the exact output, and retains measured peak working memory that stays flat as the input grows |
| G-082 | open | A platform seam for Wizard's OS: host tooling and shipped runtime have distinct dependency budgets, host effects go through one target driver, and a `no_std` plus `alloc` runtime path is preserved; the OS receives a core Wasm module as a backend output format whose imports map onto that driver, while the Component Model stays the only foreign trust boundary (decided 2026-09-06 under [ADR-0128](docs/decisions/0128-there-are-two-foreign-boundaries.md)) | none | none yet | Host and OS driver contracts for handles, ring I/O, monotonic time, console, spawn, and the bootstrap channel; no fake environment or filesystem-root APIs; one core module runs on the OS driver with the same output as the VM |
| G-134 | open | `std.secrets` joins the minting core under the effect `secrets`, a sibling of `random` that never rolls up under it: `token`, `int`, `wrap`, fixed-time `equal`, explicit `expose`, and the opaque `Secret` holder that renders `<redacted>`, has no `==`, cannot key a map and is zeroed when freed, with a seeded simulation twin; `std.crypto` SHA-256 and HMAC-SHA256 in ordinary Wizzy; `bytes` follows G-049 | G-072 | [ADR-0139](docs/decisions/0139-secrets-are-minted-under-their-own-effect.md) | Stage M2-S3 of the [M2 delivery stages](#m2-delivery-stages), requiring stage M2-S2 of G-070 and not the whole of that row (corrected 2026-09-07). Manifests and `wzi capabilities` list `secrets` apart from `random` and as minted; `scope deterministic` refuses it; `{secret}`, `wzi` output, traces, diagnostics and test failures render `<redacted>`; `==` on a `Secret` is `error[secret-equality]` naming `secrets.equal`; both backends replay the twin under `--seed` while two production runs differ; a trace holding a `secrets` reply is written owner-only; the FIPS 180-4, RFC 6234 and RFC 4231 vectors pass whole and incrementally on every backend. The preview service's use of that token, minted and verified through `std.secrets` and nothing else, is the M2-S5 witness, not a clause this row waits on |
| G-090 | open | One `supervise`-class construct returns a structured outcome; a panicking child terminates, runs shielded cleanup, discards private state, and reports its chain; policies are propagate, convert, restart, or stop; panics stay uncatchable | G-091, G-134 | [ADR-0130](docs/decisions/0130-a-bug-kills-a-fault-domain-and-a-supervisor-reports-it.md) | Request handler, plugin, nested supervisor, resource cleanup, cancellation, and repeated-crash tests; the actor case joins at M6 |
| G-098 | open | Runtime benchmarks broaden to parsing, HTTP, crawls, compression, compiler-like graphs, strings, maps, interfaces, actors, channels, startup, size, RSS, and latency on Linux, macOS, and Windows | none | none yet | Raw per-machine records are retained; the seven-workload record stays evidence for its exact gate and never becomes a broad claim against Go |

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
| G-111 | open | The Foundation and Bootstrap Baseline is declared once every M0 record is reconciled, M1 and M2 hold, Core covers every shipped construct, the major claims are audited, one internal migration rehearsal has run, and all four crucibles pass | every M1 and M2 item | [ADR-0126](docs/decisions/0126-stability-is-earned-in-stages.md) | An immutable gate record naming commit, toolchain, language level, corpus, evidence status, limitations, and migration policy |
| G-116 | open | Language levels and migrations exist before the preview: manifest level, toolchain pin, old-level parser and checker mode, `wzi fix` migration, ordered `wzi migrate` only where needed, cross-level package policy, compatibility corpus | G-111 | [ADR-0126](docs/decisions/0126-stability-is-earned-in-stages.md) | The self-hosted compiler or a comparably large corpus migrates through a rehearsed synthetic breaking change |
| G-121 | open | Central laws rise above `specified` before strong claims, in order: authority and manifest soundness, value semantics and exclusivity, transfer and cleanup, supervision and quiescence, T5 under multicore, simulation adequacy; no theorem blocks a preview by existing on the list | G-120 | [ADR-0042](docs/decisions/0042-theory-sequencing.md) | A public formal claim waits for its evidence level; central preview claims get a retained `argued` case and an adversarial test matrix, and the `mechanized` class gates the strongest wording |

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
| G-112 | open | The production compiler and first-party tools are written in Wizzy: lexer, parser, lowering, checker, effects, formatter, package driver, diagnostics, query service, CLI, LSP, MCP, and docs; the runtime and codegen substrate may stay Rust; no mechanical transliteration | G-111 | [ADR-0127](docs/decisions/0127-self-hosting-closes-the-compiler-not-the-runtime.md) | The Wizzy compiler passes the same corpus, protocol, package, native, and component gates as stage 0 |
| G-113 | open | The fixed point is reached and retained: Rust stage 0 builds A, A builds B, B builds C, and B and C are byte-identical after explicitly normalized metadata | G-111, G-112 | [ADR-0127](docs/decisions/0127-self-hosting-closes-the-compiler-not-the-runtime.md) | Fixed-point artifacts and logs are retained and reproducible from a clean machine with a hostile input corpus and cross-backend tests |
| G-114 | open | An auditable bootstrap seed: the last required Rust stage 0 source and toolchain, or a smaller portable seed, is frozen and documented; two feature-complete production compilers are never maintained indefinitely | G-113 | [ADR-0127](docs/decisions/0127-self-hosting-closes-the-compiler-not-the-runtime.md) | The seed is documented and rebuildable; diverse double compilation is a post-preview trust milestone, not a bootstrap requirement |

## v0.5: First public preview (M5)

The first public preview is a concentrated proof, not a launch of a finished language:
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
| G-093 | open | Multicore scheduling behind the green-task model: work stealing or equivalent, task-local data confined, migration establishing the happens-before edge, cross-thread allocation and free supported | G-115 | [ADR-0135](docs/decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md) | TSan stress, scheduler model tests, fairness and latency bounds, cancellation under migration, the non-atomic RC premises, multi-platform load tests; the four obligations the model establishes are recorded before implementation in [design/concurrency.md](docs/design/concurrency.md): confinement of task-local places under migration, promotion only at actor-state and expert-cell construction, the expert module's sharing semantics, and the memory-order edge of the park, steal and resume handoff with the delayed-free allocator; T5 is re-argued on that premise under ADR-0135, with DRF-à-la-Mode as a template whose own premises are recorded beside it, and stays `specified` until then |
| G-094 | open | Actors are the normal shared-service abstraction: isolated state serialized by the runtime, colorless calls, specified mailbox bounds, backpressure, cancellation, supervision, placement, reentrancy, and shutdown | G-093, G-115 | [ADR-0135](docs/decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md) | Cache, connection manager, registry, worker pool, and actor-to-actor failure under multicore simulation and replay |
| G-095 | open | Direct shared memory lives in an expert library: closure-guarded cells, atomics, and synchronization whose access cannot escape, with suspension while holding access rejected and a stated panic law | G-093, G-115 | [ADR-0135](docs/decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md) | Counters, a read-mostly index, a contended cache, native integration, deadlock and poison diagnostics |
| G-096 | open | The owned graph platform: `Arena<T>` with typed generational handles and a standard `Graph<Node, Edge>` layer; the arena owns storage, handles are values, relationships may cycle, stale access is checked, dropping the arena reclaims the domain | G-115 | [ADR-0131](docs/decisions/0131-identity-lives-in-an-owned-graph-domain.md) | Compiler symbol graph, cyclic workflow graph, parent and back edges, deletion and reuse, stale handles, large traversal, persistence round-trip; paired scenarios exercise the laws the M3 design fixes: a handle issued before a value-semantic copy of a domain resolves in both copies, an insertion made after the copy is distinguishable across them, an unrelated domain with a matching slot and generation is rejected, removal followed by reuse is stale, and a persistence round trip remaps handles explicitly; logical retirement of a domain and the bounded reclamation of its payloads under ADR-0140 are observed apart |
| G-097 | open | Service operability is a gate: task, scope, and supervisor dumps, cancellation ancestry, deadlock graphs, mailbox visibility, structured panic chains, redacted effect traces, COW profiler, backend attribution, shutdown diagnostics | G-090, G-093, G-094, G-115 | none yet | Operators diagnose seeded failures in the reference backend service without debug-only semantics |
| G-118 | open | Package-manager distribution follows the first public release: a project-maintained Homebrew tap, WinGet and Scoop manifests, and a Nix package install the versioned `wzi` and `wizrun` release archives; GitHub Releases remain the sole binary source of truth | G-115, G-117 | none yet | Clean macOS, Linux, and Windows machines install, upgrade, run `wzi --version`, and uninstall each supported channel; every package pins the release URL and SHA-256, and the published instructions name its support boundary |

## 1.0 (M7)

Wizzy 1.0 is not "the compiler compiled itself." It is the point where the language has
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

**The calculus is the gate; no theorem is** ([ADR-0042](docs/decisions/0042-theory-sequencing.md),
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
is actually open ([alignment-2026-09-03.md](docs/research/alignment-2026-09-03.md)). That
is the mechanism working, not a failure of it: an absence claim decays, and this table is
where the decay has to be recorded.

| Theorem | Why it is open | Decided in |
| --- | --- | --- |
| **Information-flow theorem** over the labeled-value core | authority capture is separate from value/PC labels; the theorem remains track work and is not yet `specified` | [ADR-0084](docs/decisions/0084-information-flow-is-not-authority.md) |
| **Totality**: marking succeeds on every parse tree, effect rows included | the recipe is `mechanized` for types elsewhere (Hazel, POPL 2024) and imported here as `cited`. Gradual *effects* are older than that (A Theory of Gradual Effect Systems, ICFP 2014; JFP 26, 2016), so what is open is not gradualizing effects but marking them **totally**: no parse tree left meaningless | [ADR-0029](docs/decisions/0029-marked-core.md) |
| **Incremental ≡ batch** for the query spine, marks included | from-scratch consistency is proved for an incremental calculus (Incremental Computation with Names, OOPSLA 2015), so the theorem class is settled. What is open is the same property over a *marked* core, where the incremental result must agree with the batch result about the marks too | [ADR-0029](docs/decisions/0029-marked-core.md) |
| **Nursery semantics**: quiescence, error groups, shielded cleanup | no formalization of Trio-style nursery semantics was found; rechecked 2026-09-06 with the same result ([reset record](docs/research/documentation-reset-2026-09-06.md#research-recheck)) | [ADR-0031](docs/decisions/0031-liveness.md) |
| **Acyclicity**: `Data` holding transitively at every identity-owned payload ⇒ every heap is a DAG ⇒ RC is complete | the load-bearing lemma under the no-GC identity, now closed at every identity-owned payload by `Data`; `Transfer` keeps it, because a move has one owner ([ADR-0132](docs/decisions/0132-a-resource-may-move-between-tasks-atomically.md)) | [ADR-0032](docs/decisions/0032-shared-acyclic.md), [ADR-0071](docs/decisions/0071-identity-payloads-require-data.md) |
| **Simulation adequacy**: the test scheduler explores real schedules | no `mechanized` link between a simulator and a real runtime was found | [ADR-0030](docs/decisions/0030-deterministic-simulation.md) |

## Decision points

Choices the program defers on purpose, each with the event that decides it and the record
that owns it. A row here is not open law: the owning record already fixed the mechanism,
and only the named remainder waits for the evidence that decides it. Nothing above M2 is
decided early, and nothing below it stays open.

| Decision | Decided when | Owner | Candidates on file |
| --- | --- | --- | --- |
| Any collision the six accepted bit operators cause | The M1 grammar validation | [ADR-0134](docs/decisions/0134-systems-numerics-and-bytes-are-ordinary-types.md) | The operations are fixed; only the resolution of a found collision is open |
| Lockfile, policy-file and registry-protocol names | The G-073 and G-074 records, after the G-072 threat model | [ADR-0129](docs/decisions/0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md) | `wzi.lock`; a `[policy]` table in `wzi.toml` |
| The graph-domain handle and method surface, and the laws the design must settle: cross-domain handle identity, handle validity across value-semantic copies of a domain, divergent insertions into copied domains, generation exhaustion and wraparound, stale lookup, nested updates, callbacks and suspension inside a scoped update, interior-reference escape, node-payload ownership and the resources a payload may hold, logical retirement versus reclamation work, deferred destruction and accounting, serialization with explicit remapping, task transfer and sharing, and the native and component boundaries | The M3 design document, before the baseline, with the paired scenarios of G-096 as its worked examples; a random or global identity mechanism that contradicts purity, determinism or serialization is not a candidate, and a meaning other than [ADR-0131](docs/decisions/0131-identity-lives-in-an-owned-graph-domain.md)'s one-step retirement needs a superseding record | [ADR-0131](docs/decisions/0131-identity-lives-in-an-owned-graph-domain.md), [ADR-0140](docs/decisions/0140-teardown-retires-through-bounded-synthetic-turns.md) | Fixed by that document; the review's questions are kept in the [frontier integration record](docs/research/frontier-review-integration-2026-09-07.md) |
| How the self-hosted compiler of M4 obtains graph domains that are implemented at M6 | The same M3 design document names the route; no temporary API is invented and no M6 work moves silently | [ADR-0127](docs/decisions/0127-self-hosting-closes-the-compiler-not-the-runtime.md), [ADR-0131](docs/decisions/0131-identity-lives-in-an-owned-graph-domain.md); G-096, G-112 | A compatible early implementation of the fixed design pulled forward under the Gate 2 blocker rule of the [identity register](docs/vision.md#identity-register); an ordinary index-keyed representation as the supported bootstrap representation, adopting `Arena<T>` after M6; or no dependency on graph domains until after M6 |
| Whether inferred borrowing across helper calls and closure-set specialization join the WIR-M pass set | When the bounded experiments E-5 and E-6 report their success or stop criteria under the [revised evaluation criteria of 2026-09-07](docs/research/frontier-review-integration-2026-09-07.md#revision-of-the-evaluation-criteria-2026-09-07), which supersede the first proposals' measurement fields, against the retained memory gate and the G-023 pass contracts | [ADR-0010](docs/decisions/0010-memory-optimized-rc.md), [ADR-0086](docs/decisions/0086-native-execution-holds-the-performance-gate.md), [ADR-0107](docs/decisions/0107-native-optimization-follows-pointwise-proofs-and-ownership.md); G-023 | The current liveness pass with reference-counting fallback stays; E-5 admits acyclic read-only list and aggregate computations with helper calls; E-6 admits callback-heavy programs under compile-work and code-size controls; neither rejects an accepted program or adds a public annotation |
| The language-level manifest and compatibility modes | G-116 at M3 | [ADR-0126](docs/decisions/0126-stability-is-earned-in-stages.md) | Fixed by the six migration laws |
| Actor mailbox bounds, backpressure, placement and shutdown | The M6 record that makes the first actor compile | [ADR-0135](docs/decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md) | None needed before then |
| Diverse double compilation | After the first public preview | G-114, [ADR-0127](docs/decisions/0127-self-hosting-closes-the-compiler-not-the-runtime.md) | None needed before then |
| The governance model | 1.0 | [GOVERNANCE.md](GOVERNANCE.md) | Reaffirm or replace |

## Roadmap subtraction

The subtraction rubric in [docs/vision.md](docs/vision.md#feature-subtraction-rubric),
derived from the Godfile, replaces the old non-goals list: a feature is active, committed,
deferred, or refused, and every proposal is scored before it enters a table above
([CONTRIBUTING.md](CONTRIBUTING.md), [GOVERNANCE.md](GOVERNANCE.md)). A deferred
item is not refused: it re-enters through a record and an accepted program. A refused
item re-enters only when identity-level evidence changes, which the identity register in
[docs/vision.md](docs/vision.md) names per choice.

**Active before the Foundation Baseline (M1 and M2)**

- the final six-part ergonomics package (G-040 to G-045, G-055)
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

**Active before the first public preview (M3 to M5)**

- the Foundation Baseline and the language-level machinery (G-111, G-116)
- the production self-hosted compiler and tooling (G-112)
- the A builds B builds C fixed point (G-113)
- installable release artifacts (G-115, G-117)
- concise public docs and governance (G-130 to G-133)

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

## Historical implementation phases

The v0.1 and v0.2 sections and the 2026-08-24 schedule below preserve the original
implementation sequence and checkpoint evidence. Later decisions and the
[program map](#program-map) govern current work; [STATUS.md](STATUS.md) owns current
implementation limits.

## v0.1: Core language + tree-walking interpreter

**Step 1 (initial checkpoint held):** minimal spec ([docs/spec/](docs/spec/)) + example
corpus ([examples/v0.1/](examples/v0.1/)). Later accepted records reopened chapter and
corpus reconciliation; the [foundation matrix](docs/research/foundation-law-matrix.md)
indexes their current status, the
[syntax-lock handoff](docs/research/archive/syntax-lock-handoff-2026-08-26.md) records the
historical consolidation checkpoint, and the
[foundation audit](docs/research/archive/audit-2026-08-26-foundations.md) remains the historical
evidence for the recovery checkpoint that preceded it.

**Step 2:** a Rust **tree-walking interpreter** over the typed AST that runs every program
in `examples/v0.1/`. (Interpreter first, VM later, see
[ADR-0011](docs/decisions/0011-interpreter-before-vm.md).) Built in phases, each gated
on the corpus:

- **Phase 0 (done)**: workspace (`crates/wizc` library + `crates/wzi` CLI), Salsa query
  spine, lossless mode-stack lexer (full lexical spec incl. interpolation, format specs,
  reserved-token fix-its), structured diagnostics + `--json`, `wzi check` (lexical),
  `wzi new`. Gate held: both example corpora lex clean under test.
  *The normal batch CLI and shared serve/LSP/MCP session now route through the
  persistent query spine. A no-op edit reuses every query; a stable-graph source edit
  re-runs lexing, parsing, lowering, and analysis only for that module, then re-runs
  the current whole-program checker once. Import-graph changes rebuild the affected
  session. The checker boundary is one whole-program query, and finer checker
  invalidation is G-028's funded work, measured 2026-09-06.*
- **Phase 1 (done)**: resilient event-based recursive-descent + Pratt parser (newline
  significance, leading-dot continuation, whitespace-sensitive prefix ops) → lossless
  syntax tree + arena AST; `wzi check` reports syntax diagnostics. Gate held: every
  v0.1 example parses clean and the tree reconstructs its source byte-for-byte.
- **Phase 2 (behavior and safe-Rust representation gates held)**: name resolution + type inference (generics, closures with escape
  analysis, UFCS, labels/defaults, inout exclusivity), match exhaustiveness with
  witnesses, and the tree-walking interpreter (COW values, insertion-ordered maps,
  trapping Int arithmetic, Wizzy stack traces); project-local + `std.*` modules;
  `wzi run` and `wzi test`. Gate held: every v0.1 example runs against golden output
  and every corpus test block passes. The safe-Rust placeholder drains acyclic recursive
  values iteratively and represents List slices as O(1) shared windows with copy-on-write
  mutation. The final VM memory engine remains v0.2 work.
- **Phase 3 (done)**: `wzi fmt`, a Wadler/Lindig pretty-printer over the lossless
  syntax tree, one canonical style at 90 columns, comments and blank lines carried
  across, `--check` for CI. Gate held: the whole corpus is already canonical, formatting
  is idempotent, and formatting never changes a program's syntax tree.

Language surface at the original v0.1 checkpoint (the accepted ADR-0043 to ADR-0068
tranche and its exact current implementation status are indexed by the syntax-lock
handoff):

- `let` / `var` bindings, value semantics, `inout` parameters + **inout paths**
  (`&xs[i]`, `&p.x`) and O(1) shared-window, value-semantic List slices (`xs[a..b]`)
- `Int` (64-bit, overflow traps), finite `Float` (f64; non-finite results trap), `Bool`,
  `String`
- Structs (call-syntax construction, ADR-0017), enums, **restricted generics** with derived
  operation-trait bounds and type-erased execution, all-or-none explicit
  `callee<T...>(...)` application, `Option`, `Result`
- Exact `snake_case`/`UpperCamel` naming, semantic cross-file/LSP rename, module filename
  migration, and struct construction shorthand, all shared through compiler queries
- Bare local/prelude enum variants with qualification-stable ambiguity and nullary
  value semantics; imported variants remain explicitly module-bound
- Control flow: `if`/`else` and `match` as expressions; `for`, `while`, and `loop` are one
  lowered mechanism with one spelling per intent and plain `break`/`continue` (ADR-0117)
- **UFCS**: an ordinary `a.f(b)` is `f(a, b)` when that is its sole viable interpretation;
  callable fields add ADR-0049's explicit ambiguity rule. There is no separate method
  concept; string `+` is removed (`+` is numeric only).
- `??` or-else, `?.` optional chaining, tuple assignment (ADR-0022); no `++`
- Optional argument labels, constant default values, top-level `let` constants; no
  operator overloading, and one name per first-parameter type
  ([ADR-0021](docs/decisions/0021-calls-and-constants.md),
  [ADR-0037](docs/decisions/0037-surface-forks.md) §2)
- Pattern matching with exhaustiveness checking
- `try` propagation, panics, `assert`
- Always-on `{}` string interpolation with format specs
- Modules: mandatory `import path as binding` for `std.*` and project-local modules,
  with `pub` exports; load paths and local bindings are distinct, and the old bare form
  carries a machine-applicable migration. The alias becomes optional in M1 (G-041)
- `uses` effect clauses parsed (enforcement landed with v0.2)
- Test blocks (`test "name" { ... }`) + `wzi test`
- CLI: `wzi run`, `wzi check`, `wzi test`, `wzi fmt`
- Diagnostics that are structured data first, rendered text second

Memory in v0.1 remains a safe-Rust `Rc` placeholder behind the internal `Value`/`Heap`
boundary (see [docs/design/memory.md](docs/design/memory.md)). Recursive payloads use eager,
explicit-worklist destruction, and `WzList` slices share storage in O(1) before copy-on-write
mutation. Raw refcount headers, dead-object pointer reversal, deferred frees, RC
insertion/elision, and reuse remain v0.2 VM-engine work.

**Exit gate:** every `examples/v0.1/` program runs; `wzi fmt` is idempotent on the corpus.

## v0.2: Engine + honesty

- **Bytecode VM (done)**: register-based, one dispatch loop over an explicit frame
  stack (guest frames are data, which is what green threads will need), opcodes
  specialised by static type at compile time (`AddInt` vs `AddFloat`), the same
  `Value`/`Heap` underneath, and one shared builtin implementation. It is the default
  backend for `wzi run` and `wzi test`; `--tree-walk` selects the reference one.
  It was measured at roughly 2.1x the tree-walker on call- and arithmetic-heavy code
  before any memory-engine work; that reading has no retained record, so it is a
  historical note rather than a claim anyone can reproduce. The retained performance
  evidence is the native tier's, in
  [benchmarks/memory/RESULTS.md](benchmarks/memory/RESULTS.md).
  Gate held by a **differential test**: every corpus program and
  test block in the shared non-concurrent subset, plus eighteen semantics probes, must
  produce byte-identical output on both backends, including the text and stack trace of
  every panic. VM-only structured concurrency is outside that overlap; the tree walker
  refuses it explicitly.
- **Memory engine and native performance tier (performance and conformance gates held)**:
  WIR-M owns
  explicit duplicate, borrow, transfer, and CFG-edge release operations; raw non-atomic
  headers, immortal literal strings, COW uniqueness, exact-type same-frame reuse, and
  budgeted per-green-thread deferred destruction on scheduler ticks are implemented and
  counter-tested. Task finalization used to drain its remaining queue in one synchronous
  step, outside the accepted per-turn bound; it now hands that queue to the scheduler,
  which retires it at the same budget on each park and each retirement. VM teardown had
  been the one place that drained whole, because no turn remains to charge; it now takes
  synthetic teardown turns under that same bound until the queue is empty
  ([ADR-0140](docs/decisions/0140-teardown-retires-through-bounded-synthetic-turns.md)),
  and it is still skipped while any task is registered, so a machine leaving early cannot
  pay another program's bill mid-run. No drain is unbudgeted, so no counter records one.
  The benchmark gate does not measure this: none of its seven workloads retires a thread
  that still holds deferred work while others run, so its deferred counters are unchanged
  by the repair. The evidence is `a_retiring_task_hands_its_drops_to_the_scheduler` and
  `teardown_retires_wide_and_deep_structures_through_bounded_turns` in
  `crates/wizc/tests/memory.rs`
  ([readiness audit](docs/research/self-hosting-readiness-2026-09-01.md)). Targeted nightly
  Miri tests hold the raw allocator, reuse, and deferred paths. Representation-specialized
  slots, borrowed
  projections, typed loop/immediate operations, reusable payload storage, active-frame
  pooling, and heap-object-only deferred budgets materially reduce the first measurements,
  while the historical allocation-free bytecode baseline still missed native Go by
  hundreds of times. ADR-0086 kept optimized RC and brought the general Cranelift tier
  forward. General native loops and direct recursive calls now preserve scheduler turns,
  traps, fallback, and exact tracked-memory behavior. A five-sample seven-workload
  schema-3 source-bound comparison holds every row within 1.5× Go, and the runner
  mechanically refuses
  any reachable loop or recursive hot path that would cross the generic VM boundary. The
  retained record carries all raw samples, executable and toolchain identities, and source
  hashes. Native aggregate arenas remain VM-state-local while one ownership-released
  high-water buffer is reused by the compiled program
  ([ADR-0107](docs/decisions/0107-native-optimization-follows-pointwise-proofs-and-ownership.md),
  [performance record](benchmarks/memory/RESULTS.md)).
- **Dial-3 authority and full capture model (done)**: rank-1 inference over the call graph
  (transitive, fixpointed through recursion, implicitly polymorphic in `fn`-typed
  parameters); private `uses` clauses checked in both directions and public clauses held
  as canonical authority ceilings, with machine-applicable fixes;
  `effect <path>` declarations, so the compiler hard-codes no effect list; canonical
  sorted-and-rolled-up rendering shared by `wzi fmt` and `wzi fix`; `wzi effects`;
  `std.time` and `std.random` added with their namespaces. The `uses`-line **merge
  driver** ships too (`wzi merge`): it resolves a conflict only when the two sides differ
  nowhere but their clauses. Its base-aware set merge preserves removals, combines
  private additions, and refuses to invent divergent public compatibility headroom
  ([ADR-0103](docs/decisions/0103-uses-merge-is-base-aware.md)). Nominal
  module-owned identities, visibility, provenance, forwarding positions, cleanup type
  positions, behavior facets, and unknown/top now form one summary spine. Stored
  structural callables deliberately lose authority precision; effect rows in stored
  function types are M1 work (G-047) and capability values below the root are M2 work
  (G-070).
- **Six operation traits and ordering keys (done)** ([ADR-0024](docs/decisions/0024-derived-traits.md),
  [ADR-0071](docs/decisions/0071-identity-payloads-require-data.md),
  [ADR-0069](docs/decisions/0069-float-order-agrees-with-equality.md),
  [spec/10](docs/spec/10-traits.md)): `Show`, `Eq`, `Ord`, `Hash`, `Data`, and `Copy` are derived
  structurally and never written by hand; bounds (`<T: Ord>`, `<K: Hash, V>`,
  `<T: Show + Eq>`) are the only trait syntax, checked wherever a generic is used;
  interpolation is `Show`-checked; map keys widen to any `Hash` type; `sort` joins the
  `List` surface with finite numeric order on `Float`; `Desc` and stable `sort_by_key`
  implement ADR-0077's reversed-key and exactly-once callback law. `Copy` supplies the
  structural move/capture boundary from ADR-0082. User-declared abstraction arrives in M1
  as explicit interfaces under
  [ADR-0133](docs/decisions/0133-an-interface-is-conformed-to-explicitly.md), not as
  `trait`/`impl` blocks.
- **Structured concurrency and runtime law (done on the VM)** ([ADR-0005](docs/decisions/0005-colorless-concurrency.md),
  [spec/11](docs/spec/11-concurrency.md)): green threads on the VM with **fuel-based
  preemption** counted at call entries and loop back-edges; `spawn` + `scope` where a
  scope waits for every task it started on every exit path: end of block, `return`,
  `break`, `continue`, panic; `Task<T>.join()`; `Channel<T>` with rendezvous (capacity 0)
  and buffered sends, `close`, and `receive` reading `None` once drained; Trio failure
  semantics (the first child failure cancels its siblings and propagates outward) with
  **level-triggered** cancellation that reaches a thread which never blocks. Scheduling
  is single-threaded and *schedule*-deterministic, so concurrent programs have golden
  output, a property of this scheduler, not a language guarantee, and not the stronger
  schedule-*independence* a `deterministic` scope buys
  ([spec/11](docs/spec/11-concurrency.md)).
  The host-stack edge is **closed**: `map` and `filter` are Wizzy source in the prelude,
  on `List` and on `Option` alike, so a callback that blocks parks like anything else and
  their effect rows fall out of ordinary inference. No builtin calls back into Wizzy.
  Identity-owned messages and task results require `Data`, so the shared `Channel<T>`
  surface cannot close an RC cycle
  ([ADR-0071](docs/decisions/0071-identity-payloads-require-data.md)); M1 widens that
  crossing to `Transfer`-eligible resources by move (G-051). Observable
  cancellation, structural shielded cleanup, suspension/termination facets,
  `scope deterministic`, and production/simulation/replay driver strategies are held.
  Tree-walker concurrency remains deliberately absent: concurrency is a VM facility,
  while both backends share the driver and sequential host-effect mapping. Deadlock is a
  runtime all-blocked error; the language offers no static liveness guarantee.
- **Structural resource ownership and one unwind (done)**
  ([ADR-0015](docs/decisions/0015-object-model.md) §resources,
  [ADR-0082](docs/decisions/0082-linearity-is-structural.md),
  [spec/12](docs/spec/12-resources.md)): structural moves, use-after-move diagnostics,
  branch agreement, `inout` borrowing, partial moves/reassembly, consuming iteration,
  derived reverse-order cleanup, normal-end cleanup, and the shared
  panic/cancellation/termination unwind machine ship. Cleanup failures are suppressed
  without skipping later cleanup. `Task` and `Channel` payloads require `Data` until
  G-051 lands; no `Option`/`Result` checker exceptions exist in the language law.
- **Mutating List iteration (done)**
  ([ADR-0106](docs/decisions/0106-mutating-iteration-is-an-exclusive-element-projection.md),
  [spec/04](docs/spec/04-expressions-and-control-flow.md)): `for inout x in &place`
  evaluates one mutable List place and length, takes each element into a nonescaping
  mutable binder, and writes it back on normal loop/function control. Resolved-storage
  exclusivity keeps the internal hole unobservable while allowing disjoint sibling
  fields; structural unwind owns a taken resource element on panic, cancellation, or
  termination. Tree-walker/VM differential fixtures cover nested paths and loops, COW
  snapshots, every normal exit, `try` propagation, and abnormal resource cleanup.
- **Compiler query API (done)** ([design/compiler-architecture.md](docs/design/compiler-architecture.md),
  [design/tooling.md](docs/design/tooling.md)): `wizc::api::Session` answers
  `diagnostics`, `typeAt`, `expectedType`, `allowedEffects`, `symbols`, `hover`,
  `definition`, `effects`, `format` and `explain`. Three frontends use that query engine:
  `wzi serve` is a JSON object per line; `wzi mcp` exposes the same catalogue through a
  tool list generated from their shared dispatch table; and `wzi lsp` maps diagnostics,
  hover, go-to-definition, completion, formatting, and its other supported editor
  operations into the engine. `wzi explain <code>` carries the long-form answer for the
  codes a
  newcomer trips over, gated by a test that every explained code is one the compiler
  still emits, and `wzi check --format sarif` emits SARIF 2.1.0 for code scanning.
  `expectedType` answers **between tokens** on recovered expression paths too: the
  question is what a value written here would have to be, which is what a `???` written
  here would be, so that is what is asked: the cursor is a hole. `fits` answers at those
  positions on the same footing. A bare missing right-hand side still recovers as `Unit`
  before the query layer and cannot offer `fits`; the retained unfinished-program
  fixture records that general parser-recovery work.
  Decided and not taken: `possible_tokens` and the rest of the decoding-side queries pay
  off only inside an inference server's loop, which Wizzy does not own
  ([ADR-0029](docs/decisions/0029-marked-core.md)).

**Exit gate:** memory benchmarks within ~1.5x of Go on the churn suite; all v0.1 examples
plus the concurrency/resource examples from `examples/future/` promoted and passing.

The promotion half is **done**: the concurrency and resource sketches left
`examples/future/` for [examples/v0.2/concurrency.wzi](examples/v0.2/concurrency.wzi)
and [examples/v0.2/resources.wzi](examples/v0.2/resources.wzi), which run, format,
check, pass their test blocks, and match golden output.

The churn half is where the engine's first piece landed. What
[memory.md](docs/design/memory.md) predicted was exactly what happened: with no borrow
inference, reading a collection out of its place to pass it `inout` bumped its refcount,
so every `xs.push(x)` copied and accumulation was quadratic. `inout` now compiles as the
**ownership threading** that document specifies: `f(&x)` is `x = f(x_owned)`, the value
moves out of its place and the writeback fills the hole, and writing through a place
(`xs[i] = v`, `rows[0].push(i)`, `m[k] = v`) threads the same way through the design's
uniquify-chain. Accumulation is linear:

| Workload (release, 40k iterations) | Before | After |
| --- | --- | --- |
| `xs.push(i)` | 4393 ms | 39 ms |
| `xs[i] = v` | 7628 ms | 48 ms |
| map insert + struct `inout` + nested list | 17910 ms | 58 ms |

The tree-walker moves too, now. What [memory.md](docs/design/memory.md) rules out there
is *reuse analysis and borrow inference* (IR-level optimizations that belong in the VM
compiler) and this is neither: `f(&x)` is a move by
[ADR-0003](docs/decisions/0003-value-semantics-inout.md), so the evaluator takes the
value out of its place rather than reading a copy beside it. Reading it out was the bug.
It left the slot holding a second reference, so `Rc::make_mut` copied every time and the
copy-on-write behaviour memory.md asks this placeholder to make real from day one was
not real at all. 200k pushes went from 3m0.6s to 0.26s, and the differential gate, which
runs every shared non-concurrent corpus program on both backends and separately checks
explicit tree-walker refusal plus VM execution for concurrency, is no longer the slowest
thing in the suite.

The first comparison failed honestly: the published VM medians were 26× to 790× Go even
where counters proved no hot-loop allocation or near-total reuse. That evidence moved
the already-designed Cranelift backend before packaging in ADR-0086. The resulting native
tier was reported at 0.288× to 1.450× Go across seven rows, with matching checksums,
balanced counters, and a general control-flow/call-graph verifier rejecting generic VM
operations inside reachable loops or recursive cycles. That historical record was not
reproducible. The source-bound reruns retain every sample, executable and source
identity, and toolchain version in schema 3. The current record is
[gate-2026-09-02.json](benchmarks/memory/gate-2026-09-02.json); all seven rows hold, which
closed the v0.2 churn half before packaging. Its rows, samples, machine, and source
identity are stated once, in [RESULTS.md](benchmarks/memory/RESULTS.md), and summarized
in [STATUS.md](STATUS.md#performance-evidence).

`wzi explain-memory` is **shipped**, and reports what the engine decides today rather
than what it will decide: every place that is ownership-threaded instead of copied, what
it was handed to, and how many hops of a path a write uniquifies. Its engine footer names
the emitted last-use releases, raw headers, same-frame reuse, and green-thread deferred
drain; dynamic totals are exposed by `wizc::memory::runtime_counters`.

## What the 2026-08-24 decisions schedule

Sixteen open forks were decided at once ([ADRs 0026 to 0037](docs/decisions/README.md)).
Most were about *what Wizzy is*; these are the ones that add work, in the order they
become expensive to delay.

**Landed already**: first-parameter overloading ([ADR-0037](docs/decisions/0037-surface-forks.md) §2),
which closed the last host-stack edge and let a module hold more than one resource; `pub`
clause headroom ([ADR-0034](docs/decisions/0034-effect-versioning.md)); the grammar
reservations for `query`, `where`, `requires`, `ensures`, `spec`, `fip` and `component`;
**effect marks**, so a wrong `uses` clause no longer stops `wzi effects` or the manifest
([ADR-0029](docs/decisions/0029-marked-core.md)); and **`context_for(hole)`**, which
answers with the expected type, the scope, and the semantically related definitions.

**Pre-package foundation (held)**

- `scope deterministic`, full capture/role checking, and one production/simulation/replay
  runtime driver ([ADR-0083](docs/decisions/0083-one-runtime-driver.md))
- `Copy`, structural linearity, and one re-entrant unwind protocol
  ([ADR-0082](docs/decisions/0082-linearity-is-structural.md))
- Exact standard-library determinism requirements and a generated prelude inventory
- A closed executable Core relation and rule/surface/property index

**Pre-package performance implementation and measured gate (held)**

- General Cranelift lowering over the same WIR-M, VM/native differential coverage, and
  the 1.5× Go churn gate. The retained five-sample schema-3 record
  [gate-2026-09-02.json](benchmarks/memory/gate-2026-09-02.json) holds all seven rows
  ([ADR-0086](docs/decisions/0086-native-execution-holds-the-performance-gate.md),
  [results](benchmarks/memory/RESULTS.md)).

**Pre-package engine tranche (held: cleanup-slot unification)**

- VM and interpreter cleanup now consume each slot through one ownership discipline,
  so a second cleanup cannot silently re-close the same value. Statement-boundary traps
  unwind before host control returns, and differential and counter fixtures hold
  ([readiness record](docs/research/archive/pre-bootstrap-readiness-2026-08-29.md)).

The held cursor-as-hole query routing remains a tooling optimization, not language foundation.
Per-value information-flow inference waits for its normative chapter and for capability
sources/sinks; ADR-0084 explicitly forbids treating authority as flow evidence.

**What the 2026-08-24 corpus review added** ([docs/review-2026-08-24.md](docs/research/archive/review-2026-08-24.md))

A review of the decision corpus against the code implementing it opened five forks. All
five were decided the same day; what follows is the work they schedule, not the questions.

- **The generated corpus harness** ([ADR-0041](docs/decisions/0041-evidence-source.md)):
  agents write Wizzy against the spec and the compiler's own queries with no examples in
  context, every case in the backends' shared supported subset runs on both, and what fails
  is triaged into a compiler bug, a diagnostic that did not teach, or *the language made
  this hard to say*. Only the third reopens a decision. It was v0.2 work because the exit
  gate was the first interpretation of
  [ADR-0016](docs/decisions/0016-corpus-split-and-gates.md) with real weight, and the
  first one made needed evidence behind it; it now feeds the algorithm crucible of G-110
- `wzi fix` stops writing inferred clauses, and hover, `wzi effects` and the doc renderer
  become the normative place to read them
  ([ADR-0038](docs/decisions/0038-signature-disclosure.md))

**M1**

- `Json` as an additional derived trait ([ADR-0027](docs/decisions/0027-serialization.md)),
  beside the interfaces batch, because the G-046 serializer crucible needs both

**M2**

- Effect-aware semver and `diff_certificate` ([ADR-0034](docs/decisions/0034-effect-versioning.md)):
  weeks of tooling, and the cheapest of the candidate contributions G-123 keeps as
  candidates. The manifest, the
  registry listing and the install diff carry **declared beside inferred**, the way
  `wzi effects` already does: a `pub` clause is a promise, and headroom nobody can see is
  headroom every author takes. ADR-0034 waits for the ecosystem to show that habit before
  reacting; showing both sets costs nothing and does not need a registry to exist first
- The component boundary ([ADR-0026](docs/decisions/0026-interop-components.md)), which
  is also the Wasm backend, now beside the native C-ABI boundary
  ([ADR-0128](docs/decisions/0128-there-are-two-foreign-boundaries.md)): a Wizzy program
  *is* a component, and a native library is a contract-checked binding
- The standard library's outer ring ([ADR-0028](docs/decisions/0028-stdlib-scope.md)),
  each minting capability shipping with its simulated twin, with `std.secrets` and its
  `Secret` holder (G-134,
  [ADR-0139](docs/decisions/0139-secrets-are-minted-under-their-own-effect.md)) landing
  before `net` (the paragraph under M2 above is the canonical statement)
- `fip` inferred and displayed, checked identically on every backend
  ([ADR-0040](docs/decisions/0040-fip-compatibility.md)), and
  `interface_diff` widened from effect-breaking to clause-breaking so every public clause
  carries the compatibility rule
- `error[ambient-across-boundary]`: a `pub` item in an imported package may not reach
  ambient authority ([ADR-0039](docs/decisions/0039-ambient-boundary.md)), with a
  capability-passing program promoted out of `examples/future/` into the running corpus
  the day attenuation lands

**M6**

- `Shared<T>`, acyclic by type, inside the expert shared-memory module of
  [ADR-0135](docs/decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md)

**Deferred from active scope, decided and kept**: `query fn` and `Source<T>`
([ADR-0035](docs/decisions/0035-query-fn.md)); the verification dial's e-graph notch
([ADR-0036](docs/decisions/0036-verification-dial.md)); flow-label inference and
`declassify` as a capability, inferred and displayed, written into source only when
asserted ([ADR-0038](docs/decisions/0038-signature-disclosure.md)), which is the full
information-flow language the subtraction below defers; and the tagged-string protocol
([ADR-0064](docs/decisions/0064-tag-protocol-deferred.md)), listed with its ground below.
