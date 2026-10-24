# ADR-0167: The integrator declares M1 rows as release delegate

- Status: accepted
- Date: 2026-10-24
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

[scripts/declare_rows.py](../../scripts/declare_rows.py) drafts one batched declaration:
it refuses a row whose dependencies are not held, binds every evidence manifest to the
declared revision by digest, and writes a record whose judgment cells read `FILL` until
the declarer completes them. `apply` then sets the rows `held`, and
`crates/wizc/tests/records.rs` refuses a held row that links no declaration record.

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

## Rejected

- Keeping owner-only declaration for M1. It makes review time, not evidence, the critical
  path.
- An unnamed or standing delegation. GOVERNANCE.md forbids a delegation that silently
  transfers release authority; this one is written, scoped to M1 and revocable.
- Letting the delegate amend acceptance. A row holds on the acceptance the owner wrote, or
  through a superseding owner decision.

## Interactions

- **Records gate:** unchanged. A delegated record is a `declaration` record in the research
  index like any other, and the same refusals apply.
- **Declaration tooling:** `declare_rows.py draft --declarer release-delegate` writes the
  record in the delegate's name and cites this decision.
- **Later milestones:** the delegation ends with M1; M2 and later need their own naming.

## Migration status

M1 only. Owner declarations remain valid alongside delegated ones, and the owner may revoke
the delegation or reopen any delegated declaration at any time.

## Acceptance

`scripts/test_declare_rows.py` checks that a delegated draft names the delegate and cites
this decision; `crates/wizc/tests/records.rs` and `python scripts/lanes.py --check` pass
with the integrator named in docs/lanes.md.

## Rationale

The declaration's value is its evidence bar, not who signs it. A written, scoped and
revocable delegation keeps that bar and removes the wait, which is the delegation model
GOVERNANCE.md already describes.

## Revisit if

A delegated declaration is reopened because its evidence did not hold, or the owner wants
declarations back at the weekly sitting.
