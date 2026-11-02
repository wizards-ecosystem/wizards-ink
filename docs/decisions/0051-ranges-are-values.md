# ADR-0051: Ranges Are Values

- Status: accepted
- Amended by: [ADR-0175](0175-five-cuts-give-each-job-one-spelling.md) (a list slice is `xs[window]`)
- Extended by: [ADR-0178](0178-standard-library-gaps-are-decided-per-gap.md) (`reversed()` returns a `Stride`; `Range` is unchanged)
- Date: 2026-08-25

## Problem

[04 — Expressions and Control Flow](../spec/04-expressions-and-control-flow.md) says ranges
"appear only in those two positions" — a `for` header and a match pattern. `let r = 1..5`
is `error[range-position]`.

A range that cannot be bound, passed or returned is a special form, and Wizzy has very few.
The pull is immediate and concrete: `xs[2..5]` already exists, so indexing takes a range
*syntactically* while refusing one you computed. A slice bound produced by a function, a
window stored in a struct, a parser's span — none can be expressed.

## Decision

**`Range` is an ordinary type.** `a..b` and `a..=b` both produce it; the value carries its
start, its end, and whether the end is included.

```wzi
let window = 2..=5
let part = xs.slice(window)

fn clamp(r: Range, limit: Int) -> Range { ... }

for i in window { ... }
```

- One type, not two. `..` and `..=` do not produce different types.
- `Int` only, and not generic. That is all the syntax produces.
- Iteration stays lazy: `for i in 0..1_000_000` allocates nothing.
- In **pattern** position, `a..b` is always a range pattern over the scrutinee's value —
  never a literal `Range` to compare against. Matching a `Range` value uses a binding or a
  struct pattern.
- The empty-range rule is unchanged: an exclusive range with `start >= end`, or an
  inclusive range with `start > end`, runs a loop zero times rather than failing.
  `5..=5` contains that one value.

## Rationale

Every language with range syntax makes it a value — Rust, Swift, Kotlin, Python. None keeps
it as a special form, because ranges immediately want to be passed and returned.

Rust ships two types, `Range` and `RangeInclusive`, and it is a long-standing wart: they do
not unify, so generic code handles both. Kotlin ships one. One type carrying a flag has no
downside that the two-type split avoids, and it removes a distinction users would otherwise
have to thread through every signature.

Generic `Range<T>` was refused for now. It would work over any ordered type and give
`"a"..="z"` and future date ranges free, but v0.1 syntax can only build `Int` ranges, so the
generality would be unexercised — and an unexercised generic in the prelude is a
commitment made without evidence.

The pattern-position rule is the one genuine ambiguity this decision introduces. Once
`1..=9` denotes a value, `match n { 1..=9 => ... }` could be read as "an `Int` in that
range" or "a `Range` equal to that one". Range patterns win, unconditionally, because they
are what the syntax is for in that position and because matching a `Range` value has other
spellings while matching a number in a range does not.

## Revisit if

A program needs a range over something that is not an `Int` — most plausibly `String` keys
in a sorted map, or dates. That is the trigger to make `Range` generic, which is a widening
and breaks nothing.
