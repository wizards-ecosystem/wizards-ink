# ADR-0155: Milestone evidence follows delivery stages

- Status: accepted; delivery mapping specified, no new milestone declaration
- Date: 2026-10-10
- Amends: the delivery timing in [ADR-0132](0132-a-resource-may-move-between-tasks-atomically.md), [ADR-0134](0134-systems-numerics-and-bytes-are-ordinary-types.md), and [ROADMAP.md](../../ROADMAP.md)
- Amended by: [ADR-0176](0176-performance-numbers-are-information-not-doors.md) (Tier A's thresholds and Tier B's Foundation requirement stop being binding)
- Reaffirms: [ADR-0148](0148-checks-run-in-tiers-and-rows-are-declared-in-batches.md) and [ADR-0149](0149-a-row-starts-on-its-design-and-holds-on-its-evidence.md)

## Problem

M1's exit required every row in its table to hold. Several acceptance clauses require
M2's native bindings, components, attenuated capabilities or package updates, while M2
starts only after M1 holds. Permanent Core, cost and crucible obligations also cover
actors and other later features. Those requirements cannot be discharged at M1 without
either a dependency cycle or a false completion claim. The owner-approved M1 completion
plan of 2026-10-10 explicitly separates their delivery stages.

## Program

The [compiler rehearsal](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-15-m2/generated/selfhost/src/ast.wzi) needs binary values, AST
updates and checked error propagation before it can become a production compiler.
The [algorithm corpus](../../generated/problems/README.md) exercises the same value
semantics without a package manager. SQLite and zstd in the
[M2 integration witness](../../ROADMAP.md#m2-delivery-stages) need actual foreign
libraries; a simulated byte-buffer program cannot qualify those calls.

## Decision

M1 qualifies implemented language behavior on its current execution paths. Native
library integration and the Wasm canonical ABI remain G-077 and G-078 acceptance.
Current tasks, channels and resources qualify transfer at M1; scoped capability
delegation, foreign resources, supervision and actors extend that evidence when those
features ship. M1 produces authority facts, and M2 qualifies their use across package
updates. M1 qualifies executable algorithm, compiler and backend-shaped programs;
M2 supplies the package and interop application. The cost model, exhaustive handoff
matrix, permanent crucibles and Core retain explicit later stages in the
[M1 delivery table](../../ROADMAP.md#m1-delivery-stages). Their full rows remain open
until all their acceptance holds.

G-054 qualifies observations of current task scheduling, actual waits, cancellation
checkpoints and synchronous host callbacks at M1. G-077 and G-078 extend those same
contracts with real foreign and component calls, including blocking and affinity.
Native value-storage synchronization does not stand in for a foreign dirty call.
Static behavior summaries, observed transitions and measured durations remain separate
facts; current-path evidence cannot certify an unimplemented foreign boundary.

The table is the completion boundary, not permission to bypass a dependency. Existing
start and hold prerequisites, Tier A thresholds, Tier B's Foundation requirement,
independent review and owner batch declarations remain binding. Historical evidence
retains its source revision and scope. No status changes follow from this record alone.

## Rejected

- Requiring future boundaries at M1: M2 would depend on evidence obtainable only in M2.
- Declaring permanent rows complete on current tests: future extensions would lose their
  independent ownership, Core and cost obligations.
- Waiving qualification to unblock implementation: accepted design and executable code
  do not replace retained evidence or an owner declaration.

## Interactions

- Memory, effects and authority: their existing contracts are unchanged; later boundary
  evidence is separately attributable.
- Concurrency: current transfer evidence cannot certify unimplemented actors or supervisors.
- Tooling: compiler facts precede consumers in package and foreign tooling.
- Native and component boundaries: G-077/G-078 own actual ABI and library qualification.
- Self-hosting: the M1 rehearsal qualifies ordinary compiler work; production self-hosting
  and the A to B to C fixed point remain M4.

## Migration status

Project sequencing only. No source changes meaning, no acceptance clause is deleted,
and no language level or migration epoch is introduced.

## Acceptance

The roadmap maps each M1 stage to its rows, owner, prerequisites and observable exit,
and names every deferred boundary's delivery row. [`crates/wizc/tests/program.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/program.rs) checks
the stage graph and rejects a dependency on an M2 stage from an M1 stage. Existing
row and lane checks continue to enforce the declared prerequisites. This record does
not qualify any compiler, runtime or human-study result.

## Rationale

Evidence can certify only the boundary exercised. Separating delivery stages removes
the cycle while retaining the stronger final obligation. This uses the existing stage
mechanism already applied to M2 secrets and networking, with no additional row status.

## Revisit if

An accepted M1 program demonstrably requires a later boundary to run, or a stage omits
an existing acceptance clause. Correct the owning stage and its dependencies before
declaring it held.
