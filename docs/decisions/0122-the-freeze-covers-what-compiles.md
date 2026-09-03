# ADR-0122: The Freeze Covers What Compiles

- Status: accepted
- Date: 2026-09-03
- Extends: [ADR-0056](0056-reserved-ledger.md),
  [ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md),
  [ADR-0118](0118-unreleased-migrations-close-with-their-spelling.md)

## Problem

The syntax freeze is scheduled for v0.3, and
[phase-3.5](../research/phase-3.5-syntax-freeze.md) says why: at v0.3 third-party code
exists and a syntax change becomes ecosystem-breaking, and at v0.4 self-hosting makes every
change a two-stage migration of an artifact written in the thing being changed.

What the freeze *covers* has never been decided. That is not a pedantic gap, because the
language is full of forms no program can compile with, and they fall into visibly different
cases:

- `fn() -> Int uses io` parses and is refused by `effect-in-type`, which names v0.3.
- `actor A {}` is refused by `reserved-word`, which names v0.3.
- `a::b` is refused by `no-path-colons`, which offers the fix.
- `sql"select 1"` is refused by nothing in particular. It lexes as the name `sql` and a
  separate string, so a reader gets "cannot find `sql` -- did you mean `shl`?" followed by
  "expected a newline to end the statement".

[ROADMAP.md](../../ROADMAP.md) asserted of the last one that "the lexical form stays
reserved so the syntax freeze covers it." It is not reserved, and the assertion was the
only thing standing behind it.

Without a rule, the freeze goes one of two wrong ways. It over-commits, fixing the spelling
of features no program has exercised, so v0.3's own implementation work cannot correct a
shape that turns out to read badly. Or it under-commits, and the reserved ledger
[ADR-0056](0056-reserved-ledger.md) built means nothing at the moment it is supposed to pay
off.

## Decision

**The freeze fixes what an accepted program means. A form no program can compile with is
reserved, not frozen.**

Every form sits in exactly one of three places.

**1. Frozen.** Forms that compile today. Their spelling and their meaning are fixed
together, and changing either is a break, governed by
[ADR-0063](0063-migration-mechanics.md). This is what the freeze is for and it is the whole
of what it promises.

**2. Reserved.** The words and characters held by [ADR-0056](0056-reserved-ledger.md), plus
any form that parses and is refused by a diagnostic naming the phase that delivers it.
Today: `actor`, `shared`, `query`, `fip`, `component`, `requires`, `ensures`, `spec` and
the reserved characters, plus `fn() -> T uses E`.

For these the freeze commits **one** thing: the shape stays unavailable to anything else,
so the feature has somewhere to land without reopening the lexer or the grammar after the
freeze. It does not commit the eventual spelling, the eventual meaning, or that the feature
arrives at all. A reserved form becomes frozen the first time a program compiles with it,
and not before.

**3. Neither.** Everything else a program cannot express. These need no reservation,
because a program that is rejected today and compiles tomorrow is not a break: nothing
depended on the rejection.
[ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md) and
[ADR-0118](0118-unreleased-migrations-close-with-their-spelling.md) already say this about
unreleased spellings, and the freeze does not change it. **Tagged strings are here**, not in
(2). `sql"..."` is refused as an unknown name beside a string, and giving that form meaning
later takes nothing from anyone.

A form belongs in (2) only when something would otherwise claim its shape. `uses` in a type
position earns it, because without the refusal a later effect row would collide with
whatever grammar grew there. A word touching a string does not, because nothing else wants
that shape.

## Rationale

The distinction that does the work is between a *shape* and a *meaning*. Reserving a shape
costs users a spelling and buys the freeze a landing site. Freezing a meaning costs the
implementation its freedom to get the feature right. Conflating them is what produces
either a language that cannot finish its own roadmap or a ledger that protects nothing.

The alternative was to reserve every planned form now, on the theory that a freeze should
freeze everything. It was rejected because it inverts the evidence rule
[CONTRIBUTING.md](../../CONTRIBUTING.md) sets: a syntax decision is made by writing the
program first and seeing whether it reads better. A form no program has ever compiled has
had no such session. Freezing it would be deciding by schedule rather than by program,
which is the one thing this project's process exists to prevent.

The opposite alternative, reserving nothing and letting v0.3+ take whatever grammar it
needs, was rejected because it makes the freeze a promise about the lexer that the lexer
cannot keep. `uses` in type position is the concrete case: it has to be refused now, or the
shape is available for something else to take.

This also gives the reserved forms a standard to meet, and the standard is already met.
Each names the phase that delivers it inside its own diagnostic, which is what AGENTS.md
requires of anything not yet done: fail clearly and say which phase delivers it.

## Consequences

- ROADMAP's tagged-string sentence is corrected. The lexical form is not reserved, and the
  freeze does not need it to be.
- The pre-freeze review of the surface is bounded by this rule. A concern about a spelling
  that no program compiles with is not a freeze blocker, which is what the 2026-09-03
  review found for three of the four items it examined
  ([alignment-2026-09-03.md](../research/alignment-2026-09-03.md) is the positioning half;
  [the freeze slate](../research/phase-3.5-syntax-freeze.md) holds the rest).
- Adding a form to (2) after the freeze is itself a breaking change, since it takes a shape
  that was previously available. New reservations belong before the freeze or in a major
  version.

## Revisit if

- A reserved form's eventual design wants a different shape than the one reserved. That is
  allowed and expected; the old shape is then released under
  [ADR-0056](0056-reserved-ledger.md)'s third heading, and releasing a shape is not a break.
- A form in (3) turns out to have been depended on as a rejection, for instance by a tool
  that treats the error as a signal. Nothing does this today, and a tool that did would be
  depending on something no document promised.
