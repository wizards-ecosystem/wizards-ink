# ADR-0088: Deterministic Scopes Count Owners by Task

- Status: superseded by [ADR-0182](0182-scope-deterministic-leaves-the-language.md)
- Superseded by: [ADR-0182](0182-scope-deterministic-leaves-the-language.md) (the form this record disciplined left the language)
- Date: 2026-08-29
- Amends: [ADR-0083](0083-one-runtime-driver.md)

## Problem

ADR-0083's schedule-independence guarantee is stated over *lexical* task owners, and the
checker counted owners that way. Two program shapes satisfy the letter while breaking the
guarantee the wording exists to deliver:

- A `spawn` inside a loop is one lexical site but a fresh task every turn. Two turns'
  tasks sending on one channel race exactly like two spawn sites; a probe diverged
  observably across simulation seeds while checking clean.
- A helper's deterministic scope is checked once at its definition, with a distinct
  synthetic identity per channel parameter path. A call handing the same channel to two
  of those paths gives one runtime channel two "owners" the definition-site check cannot
  see.

Separately, the checker counted panic-path cleanup effects among a scope's facts. ADR-0083
carves panics out of the contract, so a `close` reachable only by panic was a systematic
false rejection — while exit- and cancellation-path cleanup genuinely interleaves and must
stay counted.

## Decision

Owners are counted by task, not by site:

1. **A loop spawn is a plural owner.** A spawn site inside a loop conflicts with itself
   for any channel or driver operation — unless the channel is provably as fresh as the
   task: allocated inside the same loop (directly or anchored at a call made inside it),
   so each turn's task pairs with each turn's channel.
2. **Calls keep parameter identities distinct.** A call into a function that transitively
   opens a deterministic scope may not pass one channel identity into two of its
   parameter paths (`deterministic-channel-aliased`). Known identities are compared; the
   scope's own checks still cover identities that go unknown.
3. **Cleanup facts follow cancellation reachability.** Cancellation is delivered at
   suspension points, so a value whose live range never crosses a suspension or
   termination operation can only be cleaned by a panic, and its cleanup stays outside
   the scope's facts. A value live across one keeps its cleanup counted, because exit and
   cancellation run it on non-panicking executions.

## Consequences

- The conservative side of each rule rejects programs a finer analysis could accept:
  a loop spawning senders on channels handed in from outside is refused even when the
  collection happens to be duplicate-free, because element distinctness is not a fact the
  identity analysis can prove.
- The precise long-term shape is to move send capability into the type system as a linear
  endpoint, letting the existing structural linearity checker enforce one-owner by
  construction and retiring most of the identity dataflow. That direction is researched in
  [linear channel endpoints](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/linear-channel-endpoints.md) and is a separate
  decision.

## Revisit when

The linear-endpoint design is accepted, or real programs surface where rule 1's freshness
anchor or rule 2's known-identity comparison is too coarse to live with.
