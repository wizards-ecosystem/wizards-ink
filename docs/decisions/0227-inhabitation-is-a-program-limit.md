# ADR-0227: Inhabitation is a program limit

- Status: accepted
- Date: 2026-11-29
- Extends: [ADR-0177](0177-three-kinds-of-compiler-limit.md) (one more structural program limit)

## Problem

A struct or enum that can never hold a value is refused (`unconstructible-type`,
[chapter 3](../spec/03-types.md)). The compiler decides it exactly: whether each declaration can
hold a value at every pattern of its type arguments, each argument able to hold one or not, that
the declarations' fields apply each other at, solved from below and from above. A declaration that
passes its parameters back to itself in a different order each time, with an empty type among
them, reaches every one of those patterns, twice as many with each parameter:

```wzi
enum Void {}

struct Rotate<A1, A2, A3> {
    empty: Rotate<A2, A3, Void>
    full: Rotate<A2, A3, A1>
}
```

Measured before this decision, with a debug `wzi` on the desktop: twenty parameters took 19.6 s and
399 MB before `Rotate` was refused, and twenty-four stopped after 153 s on the `storage` request
limit, which names no declaration. A request limit is no verdict (ADR-0177), so the same program
could pass on a larger profile and fail on a smaller one.

## Decision

**The patterns one declaration needs are a program limit: 1,024.** A declaration that would need
more is refused with `inhabitation-limit` on its name, and no `unconstructible-type` is reported
for that program, since the check gave no answer.

**The count is a function of the program alone.** Each solve, from below (every pattern starts
empty) and from above (every pattern starts holding a value), runs in rounds:

- Before the first round the table holds each struct and enum at the pattern where every argument
  holds a value, at the solve's starting value.
- A round evaluates every pattern in the table against the values the previous round left. A struct
  reads every field and an enum every payload of every variant, with no early stop. A field type
  `D<T1, ..., Tn>` reads `D` at the pattern of whether each `Ti` holds a value; a pattern the table
  lacks reads as the starting value and joins the table. The round's results become the values only
  when the round ends.
- The solve ends after a round that changes no value and adds no pattern.

A declaration's count is the number of its patterns in the table. A solve stops at the end of the
first round that would add a 1,025th pattern to some declaration, and every declaration past the
limit in that round is refused. The solve from above runs only when the solve from below stopped
under the limit. Since a round reads nothing it writes, neither the order the declarations are
written in nor the order a compiler visits them can change what is asked. A compiler need only
re-evaluate, in each round, the patterns added by the previous one and those that read a pattern
whose value it changed: the others would ask the same patterns and give the same values. A chain
`S1 { x: S2 } ... SN {}` then costs work in proportion to `N`.

A pattern a round asks only because a value it read had not yet settled still counts. With
`enum E { One }`, a field `R<E, ...>` of `R` asks `R` once with `E` empty, in the first round of the
solve from below, before it asks `R` with `E` holding a value.

The value comes from the corpus, the standard modules, the examples and the Wizzy compiler at this
date: no declaration in them needs more than two patterns (`Option`, `Result`). 1,024 leaves 512
times that, admits a rotation through ten parameters, and refuses an eleventh. Past the limit the
refusal comes at once: twenty and twenty-four parameters are refused in 0.1 s and 47 MB, the whole
`wzi check`.

The limit is in [chapter 9](../spec/09-modules.md#program-limits) beside nesting and type size.

## Consequences

- The exact computation stays; only a declaration that would cost exponential work is refused, by
  name, in every tool alike.
- A program refused here is fixed by passing fewer type parameters back to the declaration in its
  own fields.
