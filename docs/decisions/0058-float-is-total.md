# ADR-0058: `Float` Is Total — No NaN, No Infinity

- Status: accepted
- Date: 2026-08-25
- Amends: [ADR-0013](0013-numeric-semantics.md)
- Supersedes: [ADR-0018](0018-research-pass-refinements.md)'s canonical-NaN and IEEE
  equality premises
- Extended by: [ADR-0069](0069-float-order-agrees-with-equality.md) (`Float` order)
- Amended by: [ADR-0134](0134-systems-numerics-and-bytes-are-ordinary-types.md) (raw IEEE floats beside finite `Float`; the derived-trait tables
  stay `Float`-only)

## Problem

`print("{2.0}")` emitted `2` while `0.25` emitted `0.25`, and it was specified nowhere.
[The generated corpus](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/generated/runs/2026-08-24-opus-5.md) records a generator
finding it in its own output and *"could not have predicted it"*. In a language where `Int`
and `Float` never mix implicitly, printing a `Float` indistinguishably from an `Int` makes
output quietly wrong.

Fixing the rendering exposed two larger gaps that nothing had stated.

**Round-tripping.** Nothing said `parse(show(x)) == x`. It matters concretely: a
self-hosted Wizzy compiler emits float literals, and if `show` is not exact the compiler
silently changes constants. Golden tests have the same dependence.

**NaN and Infinity.** [ADR-0013](0013-numeric-semantics.md) makes `Int` overflow trap and
[07 — Errors](../spec/07-errors.md) makes division by zero panic. `Float` overflow was
unspecified. If `1e308 * 10.0` yields `Infinity`, then `Infinity - Infinity` yields `NaN`,
and then:

- `NaN != NaN`, so derived `Eq` is not an equivalence relation.
- `NaN` is unordered against everything, so derived `Ord` is **partial**.
- [ADR-0024](0024-derived-traits.md) derives `Ord` structurally and forbids hand-writing
  it, so `sort()` on a `List<Float>` containing `NaN` has no defined result — and
  [ADR-0048](0048-sort-by-key.md)'s `sort_by_key` and `Desc` are built directly on that
  derivation.

This is why Rust's `f64` implements `PartialOrd` but not `Ord`. Wizzy cannot take that
route: `Ord` is derived, not implemented, so a partial order has nowhere to live.

## Decision

**1. `Float` values that are not real numbers do not exist.** An operation that would
produce `NaN` or an infinity **panics**, exactly as `Int` overflow and division by zero
already do.

```wzi
1e308 * 10.0     // panic: Float overflow
0.0 / 0.0        // panic: division by zero
```

[03 — Types](../spec/03-types.md) already ruled that a *literal* outside binary64 is an
error rather than an infinity. This extends the same rule to arithmetic.

Consequently `Eq` and `Ord` on `Float` are **total**, and sorting a `List<Float>` is always
defined.

**2. `Show` for `Float` is the shortest decimal string that round-trips exactly**, and it
always carries a `.` or an exponent.

```wzi
print("{2.0}")      // 2.0
print("{0.25}")     // 0.25
print("{1e300}")    // 1e300
print("{-0.0}")     // -0.0
print("{2.0:.0}")   // 2
```

`parse(show(x)) == x` for every `Float`. A format spec overrides the rendering, because
that is what it asked for.

## Rationale

The rendering half was the reported bug and is the easy half: a `Float` that prints as an
`Int` is a value whose type is invisible in output, in a language whose whole numeric stance
is that `Int` and `Float` never mix.

Shortest-round-trip is what Rust, Swift, Python, Go and JavaScript all ship, and it is the
only rendering that makes `show` safe for a compiler to emit.

The totality half is the consequential one. The alternatives were full IEEE 754 semantics,
and a middle position keeping `Infinity` (which is ordered) while panicking on `NaN`.

Full IEEE was refused because it breaks the derivation the language is built on. A partial
`Ord` in a language where `Ord` is derived and cannot be hand-written means `sort` is
undefined for a prelude type, and no user can fix it. That is a hole with no floor.

Keeping `Infinity` and panicking only on `NaN` preserves more IEEE behaviour and keeps `Ord`
total, since infinities order at the ends. It was refused for being a subtler rule with a
smaller payoff: the reader must then know which operations saturate and which panic, where
the chosen rule is one sentence — *an operation that cannot produce a real answer panics* —
already true of every other numeric operation in the language.

The cost is honest and is accepted: overflow checking on `Float` arithmetic, and a program
that relied on IEEE saturation must handle the panic. `Int` already pays the same cost for
the same reason, and [ADR-0013](0013-numeric-semantics.md)'s argument there — predictability
over speed — applies unchanged.

## Revisit if

Numerical code is written where saturation to infinity is the correct behaviour and a panic
is not — iterative solvers and some statistics genuinely rely on it. The answer would be an
opt-in saturating type (`Float64Raw` or similar) with its own non-derived comparison story,
not a change to `Float`.
