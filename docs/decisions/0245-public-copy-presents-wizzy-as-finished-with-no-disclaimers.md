# ADR-0245: Public copy presents Wizzy as finished, with no disclaimers

- Status: accepted
- Date: 2026-12-26
- Amends: [ADR-0183](0183-the-subtraction-gate-runs-both-ways-and-the-thesis-can-lose.md) (the
  vision page keeps the bet and its five tests and no longer lists where Wizzy expects to lose),
  [ADR-0244](0244-the-first-preview-offers-x86-64-linux-only.md) item 2 (pages name the targets
  an archive is built for and no longer list the targets without one)
- Decided by: the owner

## Problem

The README, the site, STATUS and the launch documents opened with the word "experimental". The
home page and the share image said "not for production use", and whole sections listed what was
absent, unqualified or unproven. Two accepted records asked for part of it: ADR-0183 had the
vision page state the losses Wizzy expects, and ADR-0244 item 2 had four pages say which archives
do not exist. A reader met the warnings before the language.

The owner's judgment on 2026-12-26 was that this copy hedges and disclaims, and that Wizzy is
presented as finished, state-of-the-art work. Neither earlier record's revisit trigger fired.
This record rests on that owner decision.

## Program

[README.md](../../README.md) and the site's [home page](../../site/src/pages/index.astro) are the
programs: each opens with what the compiler checks and how to build it.

## Decision

1. **Every public page describes Wizzy as a finished, state-of-the-art language**: present
   tense, capability first, with no status hedge, disclaimer or warning banner.
   [The writing guide](../writing.md#finished-with-no-disclaimers) holds the rule and its word
   list.
2. **No sentence exists only to say something is missing, unqualified or unproven.** Planned
   work lives in [ROADMAP.md](../../ROADMAP.md).
3. **A boundary the reader needs is a fact or an instruction**, written where the reader acts on
   it. [STATUS.md](../../STATUS.md#operating-notes) collects them as operating notes.
4. **Evidence discipline is unchanged.** A capability, number, platform or guarantee appears only
   when the code and its records support it, with its evidence class where the writing guide asks
   for one, and a measured number stays exact
   ([ADR-0125](0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md)).
5. **ADR-0183 and ADR-0244 are amended as named above.** The subtraction gate, the bet and its
   tests stand, and so do items 1 and 3 of ADR-0244.

## Rejected

- **Softer hedges.** A gentler warning is still the first thing a reader meets, and it still
  says nothing about what the compiler does.
- **Dropping the operating boundaries with the hedges.** A reader who is not told that native
  code runs with the host's authority is misled. That is inflation, and item 4 forbids it.
- **A status word on each page.** One label cannot describe a toolchain whose parts each carry
  their own evidence class, and the label was the hedge.

## Interactions

- **Launch gate.** The boxes in [readiness](../launch/readiness.md) that asked for copy marked
  experimental and for limitations on each surface ask for direct copy. The
  [claims matrix](../launch/claims.md) keeps the scope and evidence class of each claim as the
  internal record.
- **Evidence classes** ([design/formal.md](../design/formal.md#evidence-classes)): unchanged.
- **Memory, effects, authority, concurrency, tooling, native and component boundaries,
  self-hosting:** none.

## Migration status

None. No program's meaning changes.

## Acceptance

Review against the [checklist](../writing.md#review-checklist) in the writing guide. A phrase
match cannot decide whether a sentence hedges, so there is no automated word list.

## Rationale

A page is where a programmer meets the language. A warning repeated on every page tells that
reader less than one operating note placed where it applies, and the evidence classes already
say how each claim is known. Stating what Wizzy does, at the scope it holds, is both the more
useful page and the more exact one.

## Revisit if

A reader is shown to have been misled about what Wizzy does by a page written under this rule,
and correcting that page is not enough.
