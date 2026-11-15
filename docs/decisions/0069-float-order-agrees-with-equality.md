# ADR-0069: `Float` Order Agrees with Equality

- Status: accepted
- Date: 2026-08-26
- Supersedes: [ADR-0018](0018-research-pass-refinements.md)'s `Float` equality/order
  clause and [ADR-0024](0024-derived-traits.md)'s `Float` order
- Builds on: [ADR-0058](0058-float-is-total.md)'s finite-`Float` domain

## Problem

The implementation exposed a contradiction in the accepted trait laws. `Float` equality
was numeric, so `-0.0 == 0.0`, while its order used IEEE `totalOrder`, so
`-0.0 < 0.0`. [ADR-0024](0024-derived-traits.md) also says `Ord` implies `Eq`.

That permits an ordered value to be both equal and less than another value. Structural
derivation carries the contradiction into lists, tuples, structs, and enums; stable sort,
`min`, and `max` then observe an order that equality denies. In implementation terms,
`compare(a, b) == Equal` was not equivalent to `a == b`, which is the law generic `Ord`
code relies on.

This is new evidence against the earlier combination of numeric equality and IEEE
`totalOrder`: the two rules were each specified, but their violation of Wizzy's recorded
`Ord`-implies-`Eq` law had not been tested together. The reproducer and implementation
finding are recorded in the
[foundation audit](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/archive/audit-2026-08-26-foundations.md#r04-floats-ord-and-eq-disagree);
the corresponding scalar, aggregate, stable-sort, and backend regression is
[`one_order_for_the_whole_language-01.wzi`](https://github.com/wizards-ecosystem/wizards-ink/blob/1ccfc9136/crates/wizc/tests/fixtures/embedded/programs/vm/one_order_for_the_whole_language-01.wzi).

## Decision

Finite `Float` uses **numeric equality and numeric ordering**. Both representations of
zero are equal and compare equal:

```wzi
-0.0 == 0.0     // true
-0.0 < 0.0      // false
0.0 < -0.0      // false
```

For every `Float` value `a` and `b`, `a == b` if and only if their derived order compares
equal. Structural equality and ordering inherit the same law for every aggregate.

The sign of zero remains part of its representation and remains observable through
`Show`: `"{-0.0}"` is `-0.0` and `"{0.0}"` is `0.0`. Stable sorting therefore preserves
the input order of signed-zero ties. `min` and `max` return their first argument when the
arguments compare equal, also preserving that representation.

`Float` remains excluded from `Hash`. This amendment repairs the `Eq`/`Ord` law; it does
not turn numerical equality into an application-wide key-identity policy.

## Rationale

The coherent alternative was bitwise equality paired with IEEE `totalOrder`, making
`-0.0 != 0.0`. That preserves every representation distinction in ordering, but it makes
ordinary numerical equality distinguish two zeros and silently changes the already
accepted `==` rule.

Numeric ordering is the smaller and more predictable language. Every `Float` is finite
under [ADR-0058](0058-float-is-total.md), so ordinary numerical comparison is total once
the two zeros form one equivalence class. It restores the algebraic law, keeps `==`
unchanged, and lets stable operations preserve a representational distinction without
pretending it is a value-order distinction.

## Revisit if

A raw floating-point type is added whose purpose is to expose IEEE representation-level
identity. That type may pair bitwise equality with IEEE `totalOrder`; it does not change
the laws of `Float`.
