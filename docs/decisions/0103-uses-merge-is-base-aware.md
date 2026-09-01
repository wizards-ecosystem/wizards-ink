# ADR-0103: The `uses` Merge Is Base-Aware

- Status: accepted
- Date: 2026-08-30
- Extends: [ADR-0018](0018-research-pass-refinements.md)
- Preserves: [ADR-0034](0034-effect-versioning.md)

## Problem

The semantic merge driver ignored Git's base file and returned the union of the two
`uses` clauses. That is not a three-way merge. If one branch removed an authority and the
other left it unchanged, union resurrected the removal. For a private function that at
least produced `dead-effect`; for a public function the extra authority is permitted
compatibility headroom, so the merge silently widened a public contract.

Divergent public additions were worse. Merging `uses io` and `uses fs.read` into their
union created headroom that neither branch had reviewed, precisely where ADR-0034 requires
widening to be deliberate.

## Decision

**`wzi merge` performs a three-way set merge for each uniquely matched function clause.**

- An effect present in the base and removed by either side remains removed.
- Effects added by the sides are combined for a private function.
- For a public function, divergent additions conflict unless one side already contains
  the complete combined addition. The driver may select an approved superset; it may not
  invent one.
- The base and both sides must lex, name the same functions with the same visibility, and
  differ nowhere outside their `uses` clauses. A missing or ambiguous base match, a
  comment inside a rewritten clause, or any ordinary code change is left to Git and a
  human.

The result remains canonical: effects are deduplicated and sorted, and an empty set
removes the clause. Git's base argument is required input, not an ignored compatibility
parameter.

## Rationale

Set difference carries the intent union cannot recover. A base member missing on one side
is a removal; an effect absent from the base is an addition. This is the smallest semantic
merge that preserves both histories without inspecting bodies or guessing why inference
changed.

Private clauses are exact inferred implementation facts, so combining independent
additions is conservative and the checker still rejects any stale excess. Public clauses
are API ceilings: excess is legal by design, which removes that safety net and makes human
approval mandatory whenever neither side approved the merged ceiling.

The narrow skeleton check remains essential. A driver that also reconciles source changes
would be a general program merge system, not clause maintenance, and could silently choose
behavior.

## Revisit if

Functions acquire stable semantic definition identities across renames and overloads.
Those identities may replace unique printed-name matching, but the base-aware removal and
public-headroom laws remain.
