# ADR-0144: Concurrent work is partitioned by lane

- Status: accepted
- Date: 2026-09-13
- Amends: [ADR-0126](0126-stability-is-earned-in-stages.md) in the reading of what the
  milestone tables carry, and [GOVERNANCE.md](../../GOVERNANCE.md) in how a scoped
  delegation is written down

## Problem

The milestone tables are a dependency graph, and the repository says so: "their numeric
order does not require serial implementation". But nothing could read that graph. `Status`
did not exist; whether a row held was prose inside its Acceptance cell, phrased nine
different ways across seven affirmative and two negative uses, and the eight M0 rows were
held while saying so nowhere in-row. A reader could not ask which rows can start now, so
the plan was read the only way it could be read, top to bottom, and looked like a queue.
Sixteen rows were ready; five were widely believed to be.

The second half is ownership. A task is handed over as a contract naming exact paths, and
`scripts/check_change_contract.py` verifies at review that a change stayed inside them. But
nothing decided which paths a given contributor could be *given*. Two contracts could name
the same file, and the first anyone would learn of it is the merge. With three to five
contributors that is not an edge case.

## Program

The gate is the program, as it is for the other process records. Two executable checks:

- [`crates/wizc/tests/records.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/records.rs) holds the roadmap to six fields and a closed status
  vocabulary, refuses a held row whose Acceptance links no declaration record, refuses a
  held row that depends on one that is not held, and refuses a status value the program map
  does not define. Three negative controls prove each defect fires.
- `python scripts/lanes.py --check` holds [docs/lanes.md](../lanes.md) to a disjoint,
  complete assignment over the rows that are ready. [`scripts/test_lanes.py`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/scripts/test_lanes.py) gives every
  invariant a failing case.

## Decision

**A lane is a set of repository path prefixes one contributor may write, and the ready
roadmap rows they are working; the owner records lanes in `docs/lanes.md`, and no ready row
is left unassigned or unexplained.**

Three parts make that checkable.

*Status is a column.* Every milestone row carries `held` or `open`, and nothing else. A row
is ready when it is `open` and every row it depends on is `held`. Because a held row may
not depend on an open one, readiness is a one-step local question rather than a graph
search, which is what keeps the lane tool from re-deriving what the roadmap test owns.
Blocked is not stored; it is read off the same two columns. Sub-row granularity stays with
the delivery-stage tables that already own it.

*Grants are default-deny.* A lane may read anything and may write only
`grant(lane)`: the tracked paths under its prefixes, less the reserved paths, less the
shared surfaces another lane holds, plus the shared surfaces it holds. A path in no lane
belongs to the owner, so the fan-out points of work that has not started are single-writer
without anyone declaring a lock over them.

*A shared surface has one holder.* A carve-out sits inside a lane and is subtracted from it;
a loan sits outside every lane and is granted to one. Each names the row its hold serves,
and that row must belong to the holder. A lane needing a path outside its grant stops and
asks; the owner moves the hold and writes the contract.

The registry decides what a contract **may** name. The contract, with its exact paths and
the digest the owner recorded, is what a review enforces. There is no second enforcement
path and no write-time lock.

## Rejected

- **An issue tracker.** [ADR-0126](0126-stability-is-earned-in-stages.md) keeps the
  milestone tables the work record until publication, and that decision stands. The
  registry is not one: it has no items of its own, no lifecycle, no state machine, and no
  discussion. It is a path map over rows the roadmap already owns, and it names row ids
  without restating a single row.
- **A `partial` status.** G-028's two scale tiers are real, and a third value would have
  described them. It would also let a lane treat a partly-met acceptance as a satisfied
  dependency, which is the one thing the column exists to prevent. Delivery-stage tables
  already own sub-row granularity; adding a second mechanism for it would be two
  constructs that are secretly one.
- **A write-time lock file.** Contracts already enforce paths. A lock that a lane took and
  released itself would be a second authority over the same question, and an agent that can
  take its own lock can widen its own scope.
- **Pre-registering the known collision files.** Eight of the eleven highest-fan-out files
  belong to the surface batch, which is blocked behind G-046. A lock nobody can take, on
  work nobody can start, is inert configuration. They enter the surface table when a lane
  first needs one, and until then the registry's silence is the correct answer.
- **Deriving held-ness from the declaration records instead of a column.** It reads the fact
  from evidence rather than from the plan, inverts the ownership `docs/README.md` already
  assigns, and grows a parser per declaration.

## Interactions

- **Memory, effects, authority, concurrency:** none. No Wizzy program changes meaning.
- **Tooling:** one new script and one CI step in the `tidy` job. `docs/lanes.md` is excluded
  from the site routes as contributor instructions, as `AGENTS.md` already is.
- **Native and component boundaries:** none.
- **Self-hosting:** none. The registry is a repository process, not a compiler surface.

## Migration status

Greenfield incubation under [ADR-0126](0126-stability-is-earned-in-stages.md). No pinned
project is affected, no source compatibility is involved, and no migration epoch or
targeted diagnostic is created. The roadmap tables change shape in one commit, because a
half-migrated table fails its own test.

## Acceptance

[`crates/wizc/tests/records.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/records.rs) and [`scripts/test_lanes.py`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/scripts/test_lanes.py), as the Program section names
them, plus `python scripts/lanes.py --check` in the `tidy` CI job. The report names every
ready row and shows none unassigned.

> **Tooling note, 2026-11-23.** `scripts/lanes.py` and `scripts/check_change_contract.py`
> have left the tree; the tag `evidence-2026-11-15-m2` keeps both. Each read prose tables or a
> contract file, which the rule that no script checks prose forbids, and since
> [ADR-0218](0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md)
> the integrator holds rows and milestones by hand from retained evidence. The `tidy` CI step
> this Acceptance names never ran. Nothing now computes readiness or checks a task's paths:
> the integrator reads readiness from ROADMAP.md's `Status` column and edges, and review reads
> a task's diff against its request. [docs/lanes.md](../lanes.md) keeps the integrator, the
> reserved paths and the parked rows as prose, and no lane is active. The mentions of
> `lanes.py` in ADR-0149, ADR-0162 and ADR-0178 describe that tool as it then was.

## Rationale

Both halves of the problem were failures of encoding rather than of intent. The graph was
already a graph and the tables already said so; what was missing was a field a program
could read. The path ownership was already exact at the contract, and what was missing was
the layer above it that says which contract may exist.

Keeping those two layers separate is the load-bearing choice. Prefixes are how a person
plans; exact paths are how a review checks. Collapsing them would either make the registry
unmaintainable, one line per file, or make contracts unenforceable, one wildcard per lane.

## Revisit if

`scripts/lanes.py` needs a transitive closure or an acyclicity check. That would mean it
and `records.rs` had become one mechanism, and one of them should be deleted. Also revisit
if the reserved list grows to hold work a contributor actually needs, which would mean the
owner has become the bottleneck the lanes exist to remove.
