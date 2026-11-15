# ADR-0111: A Heap Has Multiset Equality but No Language Order

- Status: accepted
- Date: 2026-08-30
- Supersedes: the heap-ordering clause of
  [ADR-0094](0094-the-evidence-gated-collection-surface-lands.md)

## Problem

ADR-0094 says both that a heap's only observable order is the order values leave it and
that "equality and ordering" compare its elements. Those claims do not define one
language. The latter implies `Heap<T>: Ord`; the normative type chapter, checker, original
implementation, commit rationale, and acceptance fixtures all reject that trait.

The executable counterexample is concrete. Two heaps built by different insertion orders
can have different internal arrays and the same pop sequence, so they are equal language
values. Sorting a list of those heaps is rejected because choosing an order between equal
multisets would expose either the private array or a second, otherwise unused comparison
rule.

## Decision

**`Heap<T>` derives `Eq` exactly when `T` does, and equality compares the multiset of
elements. It never derives `Ord` or `Hash`.** The `T: Ord` bound maintains the priority
queue; it does not make the queue itself an ordered value.

`pop`, `peek`, and `Show` use priority order. The backing array remains unobservable, a
heap remains non-iterable, and it cannot be sorted or used as a map key or set element.

## Rationale

Multiset equality answers the identity question without leaking representation: equal
heaps return the same values with the same multiplicities. No program in the graded
catalogue asks to compare one priority queue with another, and there is no uniquely
implied order. Lexicographic pop-sequence order and a multiset order are both defensible
and different; selecting either would spend a public trait on behavior with no evidence.

This is the contract already enforced by
[`a_heap_is_not_iterable_sorted_or_a_key`](https://github.com/wizards-ecosystem/wizards-ink/blob/1ccfc9136/crates/wizc/tests/fixtures/embedded/programs/check/a_heap_is_not_iterable_sorted_or_a_key-03.wzi)
and
[`a_heap_answers_in_pop_order`](https://github.com/wizards-ecosystem/wizards-ink/blob/1ccfc9136/crates/wizc/tests/fixtures/embedded/programs/vm/a_heap_answers_in_pop_order-01.wzi).
The new record is necessary because the decision process does not let newer spec prose or
an implementation silently override an accepted ADR.

## Revisit if

A recorded program needs heaps themselves as ordered keys. A superseding record must then
choose between pop-sequence and multiset order and show why that public distinction pays
for its trait and implementation surface.
