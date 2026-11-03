# ADR-0106: Mutating Iteration Is an Exclusive Element Projection

- Status: superseded by [ADR-0181](0181-for-inout-leaves-the-language.md)
- Date: 2026-08-30
- Amends: [ADR-0003](0003-value-semantics-inout.md) and
  [ADR-0018](0018-research-pass-refinements.md)

## Problem

ADR-0018 accepted `for inout x in &xs` as v0.2 sugar for an index loop with a
per-iteration projection, but left the observable boundary unstated. In particular, it did
not say which collections qualify, when the collection place and length are evaluated,
whether the body may reach the collection through another spelling, or which exits write
the current element back.

Those omissions are ownership questions, not implementation details. An evaluator that
copies the list, a VM that leaves an element hole visible to the body, and two backends that
disagree on `continue`, `return`, or panic would all satisfy the old one-line description
while implementing different languages.

## Decision

**`for inout x in &place` is ownership-threaded iteration over the elements of one mutable
`List<T>` place.**

- The binder is one plain name and is a mutable, nonescaping projection of the current
  element. It is not a reference value and cannot be stored or returned as one.
- The collection place, including every index in a nested path, is evaluated once before
  the loop. Its initial length fixes the number of turns. An empty list runs no body.
- The collection is held exclusively for the loop. The body cannot read, assign, pass, or
  capture overlapping storage through any resolved name. Statically disjoint sibling
  fields remain accessible.
- Each turn takes the element at the next integer position, leaving an internal hole that
  source code cannot observe. Normal fallthrough and `continue` write the binder back and
  advance. `break` writes it back and exits. A `return`, including the return produced by
  `try` propagation, writes it back before leaving the function.
- Panic, cancellation, and termination do not write back. The taken element is owned by
  the active loop turn and participates in the same structural unwind as a taken `inout`
  parameter; the remaining list elements remain owned by the collection.

Ordinary `for pattern in value` is unchanged. It accepts every iterable named by the spec,
permits irrefutable destructuring, and consumes a linear iterable. Mutating iteration is
List-only because the writeback identity is its stable integer position; it does not add a
general iteration or reference protocol.

Both execution backends implement the same take/run/writeback transition. Backend
lowering may optimize the projection and uniqueness chain, but it may not replace the law
with iteration over a copied list.

## Rationale

This is the loop form of ADR-0003's existing ownership threading: a place is temporarily
owned by the operation and restored only on a normal control transfer. It gives
iterate-and-mutate one direct idiom without introducing references, lifetimes, mutable
iterators, or a second aliasing model.

Resolved storage identity is essential. Comparing source spellings rejects harmless
shadowing and misses captures that name the same outer slot differently. The exclusivity
window therefore follows the compiler's resolved body-and-slot identity, with field-path
disjointness exactly as it does for `inout` calls.

Fixing the path and length before the first turn makes side effects occur once and makes
the index-loop elaboration exact. Keeping abnormal exits on the existing no-writeback
unwind law prevents a half-mutated resource from being copied back while it is being
closed.

## Revisit if

A collection other than `List` gains a stable, unique element-place identity whose
mutation and structural-unwind laws can be stated without references or a second iterator
protocol. Performance evidence alone is not enough; the source-level identity must be
unambiguous.
