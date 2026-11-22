# ADR-0162: The surface batch starts on the implemented interface contract

- Status: accepted
- Date: 2026-10-18
- Amends: [ADR-0149](0149-a-row-starts-on-its-design-and-holds-on-its-evidence.md) (its
  edge table and the sentence that keeps every other batch row's start edge on G-046),
  [ADR-0133](0133-an-interface-is-conformed-to-explicitly.md) in the reading of its
  migration status, [ADR-0144](0144-concurrent-work-is-partitioned-by-lane.md) and
  [ADR-0150](0150-work-reaches-main-daily-by-reviewed-pull-request.md) in how one row's
  task is shaped and merged inside a completion round, and the `Depends on` cells of
  [ROADMAP.md](../../ROADMAP.md) rows G-031, G-040 to G-045, G-047 to G-052, G-056 and
  G-057
- Reaffirms: [ADR-0155](0155-milestone-evidence-follows-delivery-stages.md)

## Problem

ADR-0149 marked the hardening edges of G-046 `(hold)` so that explicit interfaces could
start, and kept every other batch row's edge on G-046 a start edge, because G-046's design
was still being built. That condition ended when explicit interfaces landed through their
third stage: declarations, conformance checking, dictionary passing on the tree walker,
the VM and the native tier, and the eight crucibles as tests
([record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/explicit-interfaces-2026-10-02.md)). What keeps G-046 open is its
own hold edges, the qualification of G-023, G-024, G-026 and G-028, and the owner's
declaration. The lane report at `8bcaed7b` listed fourteen rows that each waited on G-046
and G-031 waiting on G-028, whose remaining acceptance is likewise qualification of an
implemented spine ([record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/compiler-owned-spine-2026-10-02.md)). Read as
start edges, those edges serialized the whole surface batch behind evidence rows whose
outcome cannot change the dependent designs. This was the pending owner decision on
2026-10-11; the owner resolved it by directing that the remaining M1
implementation proceed, and the
[completion round](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/m1-surface-completion-2026-10-15.md) implemented every
dependent row as prototyping under the program map while this record was prepared.

## Program

The crucibles in `traits.rs` compiled and ran on every
backend before any dependent row started. The catalogue records
[counting_bits](../../generated/problems/counting_bits.json),
[validate_bst](../../generated/problems/validate_bst.json) and
[sliding_window_maximum](../../generated/problems/sliding_window_maximum.json) carried
claim checks written to turn red when D17 landed, each waiting on a row that waited on
G-046; the rehearsal under [generated/selfhost](https://github.com/wizards-ecosystem/wizards-ink/tree/evidence-2026-11-15-m2/generated/selfhost) carried three
`import ast as ast` clauses for the same reason. All of them are reconciled now.

## Decision

**The edges below are hold edges. Every row named starts on the implemented contract and
is declared held only after G-046, and for G-031 after G-028, holds; G-046 is still
declared only when G-020 to G-028 hold. No acceptance clause changes.**

| Row | Edge | Was | Now | Why the design reads nothing the target still builds |
| --- | --- | --- | --- | --- |
| G-040 to G-045 | G-046 | start | hold | The six forms change the parser, checker, formatter and backends; where G-043 names interface interactions, it consumes the landed conformance dispatch |
| G-047 | G-046 | start | hold | Rows are a property of function types; public interface compatibility consumes the landed signature and ceiling checks |
| G-048, G-050 | G-046 | start | hold | Numeric domains are scalar representations whose derived traits use the structural derivation that exists |
| G-049 | G-046 | start | hold | `Bytes` is a value type with builtins; no interface rule is read |
| G-051, G-052 | G-046 | start | hold | `Transfer` derives structurally beside `Data`; interfaces play no part |
| G-056 | G-046 | start | hold | Iterator interfaces are declared with the landed `interface` and `conform` forms |
| G-057 | G-046 | start | hold | `ConvertsTo` and bound dispatch are landed; `try` consumes them |
| G-031 | G-028 | start | hold | The prefix query is built on the landed spine, transaction, budgets and cancellation; G-028's remaining acceptance qualifies that spine |

G-055 keeps its start edges on G-040 to G-045, G-029 on G-051 and G-052, G-092 on G-051
and G-030 on G-055: each reads the landed forms.

**Within a completion round, a ready row is implemented as one task that crosses the
lanes its construct touches.** The registry still assigns each row to one lane for the
readiness gate, the task contract names every path the task changes, the integrator
merges completed tasks one at a time onto one candidate after each author reconciles
with it, and the merge tier runs once per candidate before `main` moves. Between rounds
and for standing rows the registry's path grants bind as before.

## Rejected

- **Keeping the start edges until G-046 is declared.** The remaining G-046 work is
  evidence about the compiler; waiting buys no design stability and costs fifteen rows.
- **Declaring G-046 held on its implementation.** ADR-0149's hold edges exist so that no
  interface is declared on a compiler that has not been hardened; this record keeps them.
- **Representation lanes with sequential handoffs per row** (source, then semantics, then
  execution). Each form would cross three contributors and three reviews; one writer per
  construct across layers keeps the design in one head, and the registry still prevents
  two tasks from working one row.

## Interactions

- **Memory, effects, authority, concurrency:** none. No Wizzy program changes meaning.
- **Tooling:** `scripts/lanes.py` and [`crates/wizc/tests/records.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/records.rs) already read the
  marker; [docs/lanes.md](../lanes.md) assigns the sixteen newly ready rows in the same
  change, since `lanes.py --check` refuses a ready row that is neither assigned nor parked.
- **Native and component boundaries:** none.
- **Self-hosting:** none.

## Migration status

Greenfield incubation under [ADR-0126](0126-stability-is-earned-in-stages.md).
Sequencing only; no pinned project, no source compatibility, no migration epoch.

## Acceptance

`python scripts/lanes.py --check` passes with the sixteen rows assigned;
[`crates/wizc/tests/records.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/records.rs) keeps refusing a held row with an open hold edge; the lane
report lists each assigned row's open hold edges.

## Rationale

The edge was marked start while its target was moving, and the target stopped moving when
the third interface stage landed. ADR-0149's own rule, that the owner marks an edge
`(hold)` only when the dependent row's design reads nothing the other row still has to
decide or build, now applies to every dependent row, and applying it is the whole change.

## Revisit if

A row started under this record has to be substantially rewritten when G-046 or G-028 is
declared. That edge was a design dependency after all, and the superseding record marks
it `start` again rather than removing the marker.
