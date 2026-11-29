# ADR-0149: A row starts on its design and holds on its evidence

- Status: accepted
- Date: 2026-09-28
- Amends: [ADR-0144](0144-concurrent-work-is-partitioned-by-lane.md) in what makes a row
  ready, [ADR-0133](0133-an-interface-is-conformed-to-explicitly.md) in its migration status
  (when explicit interfaces may start), and the program map of
  [ROADMAP.md](../../ROADMAP.md#program-map) in how `Depends on` reads
- Amended by: [ADR-0218](0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md)
  (what checks a held row's edges once `scripts/declare_rows.py` is gone)

## Problem

ADR-0144 made readiness computable: a row is ready when it is `open` and every row it
depends on is `held`. That rule reads one column as one relation, but the column carries two.
A **design dependency** means the dependent row's code is written against something the
other row still decides or builds; starting early means building on a moving target. A
**hardening dependency** means the other row supplies evidence that the compiler is fit to
carry the new work: oracles, budgets, a sanitized runtime, a scalability gate. The first
must hold before work starts. The second must hold before the dependent row is declared,
and says nothing about when its code may be written. Reading every edge as a start gate
serializes the program behind the hardening rows.

`py -3.14 scripts/lanes.py` at `2bf87be` on 2026-09-28 (exit 0; `--check` exit 0) reports
`ready and unassigned: none`, four lanes working five rows (G-023, G-024, G-026, G-028 and
G-110), `parked (11)` and `blocked (48)`. Sixteen rows are ready and five of them are
contributor work; the other eleven are parked with reasons. The report's blocked list
includes:

```
  G-046  waits on G-023, G-024, G-026, G-028
  G-055  waits on G-040, G-041, G-042, G-043, G-044, G-045
  G-072  waits on G-047, G-051
```

and fourteen rows that each `waits on G-046`: G-040 to G-045, G-047 to G-052, G-056 and
G-057. Of the seventeen rows from G-040 to G-057 other than G-046, fifteen wait on it
(fourteen directly, G-055 through G-040 to G-045); G-053 and G-054 are ready and parked
behind the spine lane. Following `Depends on` transitively, 45 of the 48 blocked rows are
G-046 or wait on it; the other three are G-031, G-121 and G-132.

G-046's four open dependencies are all hardening rows. G-028 shows the cost most plainly:
its row records that the 2026-09-06 measurement meets Tier A at 100K lines, the tier it
calls "the surface batch's door"; what keeps it open is the seven-edit invalidation
acceptance decided on 2026-09-07, a rebuild of how the checker re-checks after an edit.

G-072 is a document, a threat model with adversarial fixtures, and ten M2 rows name it
directly: G-070, G-071, G-073 to G-079, and G-134. It waits on the implementations of
stored-function effect rows (G-047) and `Transfer` (G-051), whose designs ADR-0037 section
4 and ADR-0132 already fix.

## Program

The gate is the program, as it is for the other process records. The `lanes.py` report
above is the worked case, and the tests the Acceptance section names hold the roadmap,
`scripts/lanes.py` and `scripts/declare_rows.py` to this record.

## Decision

**An edge in `Depends on` is a start edge unless it is marked `(hold)`. A row may start
when it is `open` and every start edge names a `held` row; a row may be declared `held`
only when every edge, start and hold alike, names a `held` row.**

The marker is written after the id, as in `G-023 (hold)`. An unmarked edge keeps the
meaning every edge has today, so no row changes until the owner marks one. The owner marks
an edge `(hold)` only when the dependent row's design reads nothing the other row still
has to decide or build. `records.rs` keeps refusing a held row with any dependency that is
not held, so both questions stay one step: readiness reads the start edges of an open row,
and declaration reads all of them.

A row started before its hold edges hold may have to change when they land. That rework is
the price of starting, and it stays visible, because the lane report lists the hold edges
each assigned row still waits on.

The owner marks these edges with this record:

| Row | Edge | Kind | Why |
| --- | --- | --- | --- |
| G-046 | G-020 | start | Interface resolution is written against the repaired traversal on the caller's stack (held) |
| G-046 | G-021 | start | Conformance search is a speculative checker mutation and runs inside the inference transaction (held) |
| G-046 | G-022 | start | G-022's decision places user-declared interface obligations in the split checker modules (held) |
| G-046 | G-023 | hold | The oracles check the batch's semantics; G-046's code does not call them |
| G-046 | G-024 | hold | Declared budgets and cancellation exist through the application-owned paths the row names; the open Salsa lifecycle work changes how results are retained, not how a conformance is computed |
| G-046 | G-025 | hold | The fuzz matrix gains targets for the batch; it is not an input to its design (held) |
| G-046 | G-026 | hold | G-026 hardens allocator, reuse and deferred-drop code, which G-046's design does not change |
| G-046 | G-027 | hold | A call through a conformance is an ordinary call under the declared depth budget (held) |
| G-046 | G-028 | hold | Tier A is met; the seven-edit invalidation must then cover conformances, which is evidence about G-046, not its design |
| G-072 | G-047 | hold | The threat model is written against the stored-function effect design ADR-0037 section 4 fixes; its fixtures need the implementation |
| G-072 | G-051 | hold | The same, for the `Transfer` design ADR-0132 fixes |

G-046 therefore starts now and is declared only after G-020 to G-028 hold, which is the
reading of ADR-0133's "after G-020 to G-028" this record adopts. G-046 stays the first item
of the surface batch, because every other batch row keeps its start edge on G-046. G-072,
the M2-S1 stage, starts now.

## Rejected

- **Finishing the hardening rows first.** Their remaining acceptance is large and serial:
  G-024 needs the Salsa lifecycle contract, G-026 the native heap paths under Miri, G-028
  the seven-edit invalidation. The surface batch and M2 would wait on all of it with nothing
  else ready for a contributor.
- **Deleting the hardening edges from G-046.** That loses the guarantee ADR-0133's
  sequencing exists for: no interface is declared on a compiler that has not been hardened.
- **A `started` or `partial` status.** ADR-0144 refused `partial` because a partly met row
  must never satisfy a dependency. The defect here is in the edge, not the row.
- **A delivery stage per row for its design part.** Stages already carry one row waiting on
  part of another. Using them to express the kind of every dependency would make stages and
  edges two mechanisms for one job.
- **A seventh column, `Held after`.** It changes all 80 rows and the six-field rule
  `records.rs` enforces, for a relation that is the exception. An inline marker leaves every
  unmarked row as it is.

## Interactions

- **Memory, effects, authority, concurrency:** none. No Wizzy program changes meaning.
- **Tooling:** `scripts/lanes.py` computes readiness from start edges and lists open hold
  edges per assigned row; [`crates/wizc/tests/records.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/records.rs) and `scripts/declare_rows.py` parse
  the marker and keep checking every edge. [docs/lanes.md](../lanes.md) must assign or park
  G-046 and G-072 in the same change, since `lanes.py --check` refuses a ready row that is
  neither.
- **Native and component boundaries:** none.
- **Self-hosting:** none.

## Migration status

Greenfield incubation under [ADR-0126](0126-stability-is-earned-in-stages.md). No pinned
project is affected, no source compatibility is involved, and no migration epoch or targeted
diagnostic is created. The markers, the parsers and the lane assignment change in one
commit, because an unchanged parser reads `G-023 (hold)` as an unknown row.

## Acceptance

- [`crates/wizc/tests/records.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/records.rs): the dependency parser accepts `(hold)` and refuses any
  other annotation; a held row with an open hold edge is refused, with a negative control.
- [`scripts/test_lanes.py`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/scripts/test_lanes.py): a row whose only open edge is a hold edge is ready; a row with an
  open start edge is blocked; an unknown annotation is a registry error.
- [`scripts/test_declare_rows.py`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/scripts/test_declare_rows.py): a draft naming a row with an open hold edge is refused.
- `python scripts/lanes.py --check` passes with G-046 and G-072 assigned or parked.

## Rationale

The dependency graph was right about order and wrong about which order. Interfaces must
not be declared before the compiler is hardened, and that stays true. Nothing in G-023,
G-024, G-026 or G-028 is an input to how an interface is written, so holding its code back
buys no correctness and costs the fifteen rows behind it. Marking the edge rather than the
row keeps the change where the fact is, and keeps readiness a one-step question.

## Revisit if

A row started on its start edges had to be substantially rewritten when a hold edge landed.
That edge was a design dependency, and the superseding record marks it `start` again rather
than removing the marker. Also revisit if `scripts/lanes.py` needs a transitive closure to
answer either question, which would mean the two relations no longer reduce to one step.

**Amended 2026-11-21 by [ADR-0218](0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md).** `scripts/declare_rows.py` left the tree on this date, and the tag `evidence-2026-11-15-m2` keeps it. No tool now refuses a held row with an open edge. The rule is unchanged. The integrator checks every edge, start and hold alike, while writing a record by hand, and the milestone's review reads the check again. Nothing fails if both miss an open edge. `scripts/lanes.py` still computes readiness from start edges.

> **Tooling note, 2026-11-23.** `scripts/lanes.py` has also left the tree
> ([ADR-0144](0144-concurrent-work-is-partitioned-by-lane.md), its note of this date). The rule
> is unchanged; the integrator reads readiness from the start edges by hand.
