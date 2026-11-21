# ADR-0167: The integrator declares M1 rows as release delegate

- Status: accepted
- Date: 2026-10-24
- Amended by: [ADR-0174](0174-evidence-lives-outside-the-tree-and-a-declaration-is-a-page-plus-a-tag.md),
  [ADR-0200](0200-the-integrator-declares-m2-on-what-a-tier-runs.md),
  [ADR-0218](0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md)
  (the line that later milestones need their own naming)
- Amends: [GOVERNANCE.md](../../GOVERNANCE.md) (releases and publication),
  [ADR-0148](0148-checks-run-in-tiers-and-rows-are-declared-in-batches.md) (who declares a
  batch), [ADR-0155](0155-milestone-evidence-follows-delivery-stages.md) (who declares a
  stage)
- Reaffirms: [ADR-0149](0149-a-row-starts-on-its-design-and-holds-on-its-evidence.md)

## Problem

Every M1 row is declared held by the owner at a weekly sitting. With the owner's review
time as the only path to a declaration, M1 rows whose acceptance holds on retained
evidence wait for a sitting rather than for evidence, and the roadmap stalls behind them.
GOVERNANCE.md already lets "a named release delegate" declare a milestone held, and its
delegation section requires such a delegation to be explicit, scoped and revocable. No
delegate has been named.

## Program

[scripts/declare_rows.py](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-15-m2/scripts/declare_rows.py) drafts one batched declaration:
it refuses a row whose dependencies are not held, binds every evidence manifest to the
declared revision by digest, and writes a record whose judgment cells read `FILL` until
the declarer completes them. `apply` then sets the rows `held`, and
[`crates/wizc/tests/records.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/records.rs) refuses a held row that links no declaration record.

## Decision

The owner decided on 2026-10-24 to name the integrator, recorded in
[docs/lanes.md](../lanes.md), as release delegate for M1. The delegate may declare an M1
row held, declare each M1 delivery stage qualified, and declare M1 held. The scope is
exactly that: the delegate does not decide language design, roadmap scope, acceptance,
baselines, releases, publication or repository visibility, and does not change a row's
acceptance to make it hold.

A delegated declaration meets the bar an owner declaration meets. Each row is checked
clause by clause against its Acceptance cell at one declared revision. The record names
that revision, the toolchain, the evidence for every clause, the retained merge and
unattended runs it relies on, and every limitation. A reading of an ambiguous clause is
stated in the record beside the clause it reads. A clause that is not met keeps the row
open; a delegate never reconstructs an approval or a missing run.

The delegate commits under the owner's account, so authorship cannot tell a delegated
declaration from an owner one. The record does: its opening sentence names the declarer,
and a delegated record states that the delegate accepts responsibility for it.

## Rejected

- Keeping owner-only declaration for M1. It makes review time, not evidence, the critical
  path.
- An unnamed or standing delegation. GOVERNANCE.md forbids a delegation that silently
  transfers release authority; this one is written, scoped to M1 and revocable.
- Letting the delegate amend acceptance. A row holds on the acceptance the owner wrote, or
  through a superseding owner decision.

## Interactions

- **Memory, effects, authority, concurrency, native and component boundaries,
  self-hosting:** none.
- **Tooling:** `declare_rows.py draft --declarer release-delegate` writes the record in the
  delegate's name, cites this decision and states the delegate's acceptance; `draft` and
  `apply` refuse a delegated declaration of any row outside the M1 table, and `apply`
  indexes the record as the delegate's declaration.
- **Records gate:** unchanged. A delegated record is a `declaration` record in the research
  index like any other, and the same refusals apply.
- **Later milestones:** the delegation ends with M1; M2 and later need their own naming.

## Migration status

M1 only. Owner declarations remain valid alongside delegated ones, and the owner may revoke
the delegation or reopen any delegated declaration at any time.

## Acceptance

[`scripts/test_declare_rows.py`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/scripts/test_declare_rows.py) checks that a delegated draft names the delegate, cites this
decision and states the delegate's acceptance, that applying it indexes the release
delegate's declaration, and that a delegated draft naming a row outside M1 is refused
without writing anything while the owner may still declare that row.

## Rationale

The declaration's value is its evidence bar, not who signs it. A written, scoped and
revocable delegation keeps that bar and removes the wait, which is the delegation model
GOVERNANCE.md already describes.

## Revisit if

A delegated declaration is reopened because its evidence did not hold, or the owner wants
declarations back at the weekly sitting.

**Amended 2026-11-21 by [ADR-0218](0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md).** The Interactions line "M2 and later need their own naming" is answered once for every milestone from M3 on. The integrator named in [docs/lanes.md](../lanes.md) holds rows, stages, milestones and gates, Gate 1's baseline included, with no owner declaration and no per-milestone delegation, on the terms ADR-0218 sets. This record's M1 declarations stand as made, and "declared" in them reads as "held". `scripts/declare_rows.py` left the tree on this date, and its link above points at the tag `evidence-2026-11-15-m2`.
