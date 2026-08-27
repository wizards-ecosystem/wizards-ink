# ADR-0077: Ordering Keys Are Evaluated Before Mutation

- Status: accepted
- Date: 2026-08-26
- Amends: [ADR-0048](0048-sort-by-key.md)
- Relates: [ADR-0024](0024-derived-traits.md) and
  [ADR-0071](0071-identity-payloads-require-data.md)

## Problem

ADR-0048 decides `sort_by_key` and `Desc`, but saying that each key is computed once is
not enough to run an effectful callback. The order of calls is observable, a callback can
panic or suspend partway through, and an `inout` list needs a precise failure boundary.
The record also calls one-time key evaluation faster than decorate-sort-undecorate even
though its own workaround already computes each key once.

The interrupted design audit proposed renaming `Desc` while user-defined ordering remains
hypothetical. It supplied no program or prototype satisfying ADR-0048's revisit clause.
Changing that accepted name now would be an unsupported surface fork immediately before
syntax lock.

## Decision

**`Desc<T>` remains the ordering wrapper's source name, and `sort_by_key` obtains every
key before it rearranges the list.**

`Desc<T>` is a public, compiler-known, one-payload nominal wrapper. It is constructed and
matched as `Desc(value)` and `Desc(pattern)`; its payload constructor is first-class.
It uses the ordinary enum representation. The compiler knows it only to provide the one
derived operation ordinary Wizzy code cannot declare:

```text
compare(Desc(a), Desc(b)) = compare(b, a)
```

`Desc<T>` has `Show`, `Eq`, `Hash`, and `Data` exactly when `T` has that trait. It has
`Ord` exactly when `T: Ord`. Equality is not reversed, so order still compares equal
exactly when `Eq` does. `Desc<Desc<T>>` restores `T`'s order, while `Desc<(A, B)>`
reverses the order of the whole tuple rather than reversing its fields separately.
`Desc<Float>` is ordered but remains unhashable.

`Desc` is not a resource escape hatch. A resource inside it is rejected by the ordinary
non-resource-wrapper rule.

The prelude declares:

```wzi
pub fn sort_by_key<T, K: Ord>(values: inout List<T>, key: fn(T) -> K)
```

It invokes `key` exactly once for each element, front-to-back in the list's original
order. All keys are obtained before `values` is rearranged. The callback is an ordinary
effect-polymorphic function parameter: it may perform effects and may suspend, and those
effects are inferred and propagated normally.

If key evaluation panics, is cancelled, or otherwise fails before every key returns,
`values` remains in its original order. Effects the callback completed before that failure
are not rolled back. This is a strong guarantee for the list, not a transaction over the
outside world.

After every key returns, sorting is stable. Elements whose keys compare equal retain their
original relative order. `Desc` does not reverse ties, including equal `-0.0` and `0.0`
keys.

`sort_by_key` is ordinary Wizzy prelude code, not a callback-invoking primitive. It
decorates each key with the element's original `Int` index, sorts `List<(K, Int)>`, builds
the reordered `List<T>` by index, and assigns the `inout` parameter only after the new list
is complete. The trusted primitive surface remains `sort`; `Desc` requires only the shared
derived-order override.

There are exactly `n` callback invocations, `O(n log n)` derived key comparisons, and
`O(n)` auxiliary storage.

## Rationale

Front-to-back evaluation is the collection's existing order and the only sequence a reader
can predict without another rule. Delaying mutation gives failure one simple meaning and
lets the prelude implementation enforce it without a host callback or a rollback
mechanism. Allowing effects and suspension follows the existing rank-1 function-parameter
rule; a special pure-callback type would add a second higher-order mechanism for one API.

The original index makes stability explicit and keeps `T` itself from needing `Ord`.
One-time evaluation is an effect and cost contract, not an asymptotic improvement over
decorate-sort-undecorate: this implementation is deliberately that transformation behind
the intended API.

`Desc` stays because accepted decisions are revisited by evidence, not taste. A future
coherent user-defined ordering mechanism can make the wrapper ordinary library code
without changing its source name.

## Revisit if

A real key function needs parallel evaluation, or measured `O(n)` auxiliary storage is the
bottleneck in a program where recomputing keys is unacceptable. A superseding design must
preserve exactly-once calls, deterministic observable effects, stable ties, and a stated
failure boundary.
