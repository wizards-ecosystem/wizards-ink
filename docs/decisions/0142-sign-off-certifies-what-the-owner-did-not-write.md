# ADR-0142: Sign-off certifies what the owner did not write

- Status: accepted
- Date: 2026-09-10
- Amends: [ADR-0141](0141-the-license-stays-permissive-and-the-name-carries-the-credit.md)
  decision 4

## Problem

[ADR-0141](0141-the-license-stays-permissive-and-the-name-carries-the-credit.md) decision 4
adopted the Developer Certificate of Origin instead of a contributor license agreement, and
[CONTRIBUTING.md](../../CONTRIBUTING.md) states the rule without a scope: "A commit without
one is not merged."

Wizzy has had one author, who is also the sole copyright holder and the party the
certification would be made to. On those commits the sign-off certifies that the owner has
the right to submit the owner's own work under the owner's own license. Nobody relies on
that statement, and no reader could be misled by its absence.

The unconditional rule has a measurable cost and no measurable benefit. Five commits made
after the rule landed carry no trailer, and every commit of the 2026-09-07 repair carries
none, because an agent cannot certify on the owner's behalf. Each becomes a question about
rewriting published history. The rule therefore manufactures exceptions before the first
outside contribution, the only contribution whose provenance is actually in question, has
arrived.

## Program

- [ADR-0141](0141-the-license-stays-permissive-and-the-name-carries-the-credit.md): the
  record this amends, which chose the DCO over a CLA and refused the CLA permanently.
- [ADR-0125](0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md): a published
  rule states what is actually true of the project, and is not carried because it reads
  like diligence.
- [GOVERNANCE.md](../../GOVERNANCE.md): the owner is the sole decision-maker before 1.0,
  which is the same fact this scope relies on.

## Decision

The Developer Certificate of Origin sign-off is required on every contribution from anyone
other than the repository owner, and on any commit the owner submits carrying another
person's work. The owner's own commits do not carry it, including machine-assisted work the
owner directs and submits, because the owner is the sole copyright holder and the
inbound-equals-outbound term is the owner's own. The requirement attaches from the first
outside contribution onward. Everything else in ADR-0141 decision 4 stands: no contributor
license agreement, and the DCO remains the sole instrument recording contributor provenance.

## Rejected

- **Keep the unconditional rule and sign every commit.** It reads as the tidier policy and
  a CI step could enforce it uniformly. It lost because enforcement would be checking a
  certification nobody relies on, paid for in a rewrite question at every push, and a rule
  whose exceptions outnumber its uses teaches contributors that the project's rules are
  approximate.
- **Drop the DCO entirely.** It lost because the DCO is the only per-commit record of
  outside provenance, sign-offs cannot be collected retroactively, and removing it before
  the first outside contribution leaves a CLA as the only remaining instrument, which
  ADR-0141 refused permanently.
- **Adopt a contributor license agreement for outside work.** Refused by ADR-0141 and
  reaffirmed here: its only preserved option is commercial relicensing, which the owner has
  ruled out, and it is paid for in contributors at the moment the project most needs them.

## Interactions

Memory, effects, authority, concurrency, tooling, native and component boundaries, and
self-hosting: none. Governance: [CONTRIBUTING.md](../../CONTRIBUTING.md)'s "License and
sign-off" section carries the scope, and ADR-0141 decision 4 is amended in that one respect
and otherwise unchanged. No CI enforcement is added by this record; adding one is a separate
owner decision that this scope would make cheap, since it would then apply only to commits
whose author is not the owner.

## Migration status

Nothing to migrate, and no program observes a difference. No sign-off is added to or removed
from any existing commit and no history is rewritten: the commits made between ADR-0141 and
this record are the owner's own and are within the scope decided here. Lands in the current
stage under [ADR-0126](0126-stability-is-earned-in-stages.md).

## Acceptance

`the_sign_off_rule_names_who_it_binds` in [crates/wizc/tests/law.rs](../../crates/wizc/tests/law.rs)
holds CONTRIBUTING's sign-off section to naming the Developer Certificate of Origin, the
contribution it binds, and the owner's own commits as outside it, so the published rule
cannot drift from this record.

## Rationale

A certification is worth the words it costs when someone's right to submit is not otherwise
established. For an outside contributor that is exactly the open question, and the DCO
answers it per commit, cheaply, without the paperwork a CLA imposes. For the sole copyright
holder there is no open question to answer, so the same line records nothing and the rule
that demands it produces only exceptions. Scoping the rule to the case it was designed for
keeps the instrument and discards the ceremony.

## Revisit if

A second person gains commit rights, the owner ceases to be the sole copyright holder, or a
downstream distributor requires uniform per-commit sign-off as a condition of packaging
Wizzy. Any of those restores the uniform rule, and it should then be enforced by CI rather
than by habit.
