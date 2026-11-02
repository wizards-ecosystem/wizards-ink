# ADR-0090: Numeric Operations Answer On Request

- Status: accepted
- Superseded in part by: [ADR-0137](0137-call-depth-is-a-declared-execution-budget.md) (only the fixed call-depth panic paragraph; numeric decisions stand)
- Amended by: [ADR-0175](0175-five-cuts-give-each-job-one-spelling.md) (the named shifts are gone; wrapping and saturating live in `std.num`)
- Date: 2026-08-29
- Amends: [ADR-0013](0013-numeric-semantics.md), [ADR-0058](0058-float-is-total.md),
  [ADR-0028](0028-stdlib-scope.md)
- Superseded in part by: [ADR-0134](0134-systems-numerics-and-bytes-are-ordinary-types.md) (the `wrapping_` refusal and the `Int` extrema; the
  `checked_` completeness rule extends to every width)

## Problem

`Int` overflow traps ([ADR-0013](0013-numeric-semantics.md)), a `Float` operation with no
real answer traps ([ADR-0058](0058-float-is-total.md)), and a trap is uncatchable by
design ([ADR-0004](0004-try-prefix-errors.md)). Together those three make a whole class of
program unwritable:

```wzi
fn fold(a: Int, b: Int) -> Result<Int, String> { Ok(a + b) }
```

At `Int` max that does not return `Err`. It kills the process. A compiler that folds
constants, an evaluator, a spreadsheet, a template renderer, a query planner and a parser
for any format with arithmetic in it all read numbers from somewhere they do not control,
and every one of them is killed by its own input.

This is the second of the two hard blockers the
[self-hosting rehearsal](../../generated/README.md#rehearsal-evidence) found. It
worked around it with forty-five hand-written lines of `checked_add`, `checked_sub`,
`checked_mul`, `checked_div` and `checked_neg`, each guarding against a hand-written
`int_max`/`int_min` before every operation. Getting `checked_mul`'s four sign cases right
by hand is not where a bootstrap should spend its correctness budget, and every program in
the class above has to spend it again.

The trapping semantics are not the defect. Silent wraparound and silent infinities are
worse, and [ADR-0013](0013-numeric-semantics.md) and
[ADR-0058](0058-float-is-total.md) settled that. What is missing is the other half of a
pairing the language already makes everywhere else: `xs[i]` traps and `xs.get(i)` answers,
`unwrap` traps and `unwrap_or` answers. Arithmetic had only the trap.

## Decision

**Every numeric operation that can trap on a value has a `checked_` partner that returns
`Option` instead.** The rule is complete, so there is no list to remember.

| Traps | Answers |
| --- | --- |
| `a + b`, `a - b`, `a * b` | `a.checked_add(b)`, `a.checked_sub(b)`, `a.checked_mul(b)` |
| `a / b`, `a % b` | `a.checked_div(b)`, `a.checked_rem(b)` |
| `-a`, `a.abs()` | `a.checked_neg()`, `a.checked_abs()` |
| `n.shl(k)`, `n.shr(k)` | `n.checked_shl(k)`, `n.checked_shr(k)` |
| `x.sqrt()` | `x.checked_sqrt()` |
| `Int(x)` | `x.checked_int()` |

`checked_add`, `checked_sub`, `checked_mul`, `checked_div` and `checked_rem` each carry an
`Int` and a `Float` form, which is the ordinary first-parameter-type overloading
[ADR-0021](0021-calls-and-constants.md) allows and `abs`, `min` and `max` already use.
`checked_neg`, `checked_abs`, `checked_shl` and `checked_shr` are `Int` only and
`checked_sqrt` and `checked_int` are `Float` only, because the missing forms cannot fail.

`None` means *this operation has no answer of this type*: an `Int` result outside 64 bits,
a division or remainder by zero, a shift count outside `0..=63`, a square root of a
negative, a `Float` result that is not a real number, and a `Float` outside the `Int`
range. Nothing else returns `None`, and the trapping form and the answering form agree on
every input where the trapping form returns.

```wzi
fn fold(a: Int, b: Int) -> Result<Int, String> {
    match a.checked_add(b) {
        Some(sum) => Ok(sum)
        None => Err("sum does not fit in Int")
    }
}
```

**The call-depth limit is not part of this and stays a panic.** It is now normative in
[07 — Errors](../spec/07-errors.md) at 4,000 guest frames on every backend, so a recursive
descent parser can count its own nesting and refuse deep input before the runtime does.

## Rationale

The completeness of the family is the decision, not the individual functions. Shipping the
five the rehearsal wrote by hand would leave a compiler killable by `1e308 * 10.0` and
would replace a one-sentence rule with a list of which operations happen to be covered.
[ADR-0058](0058-float-is-total.md) created the `Float` traps for the sake of a total `Ord`,
and the argument for answering does not weaken when the type changes.

**`Option`, not `Result`.** There is exactly one thing to say when arithmetic fails, and it
is that there is no answer. An error value would be a payload every call site would have to
name and no call site would inspect, and `??` and `?.`
([ADR-0022](0022-shortcuts.md)) already make `Option` the ergonomic half of the pairing.

**Not catchable traps.** Making arithmetic traps catchable was refused outright. It would
turn every panic site into a control-flow edge, put a second error channel beside `try`,
and contradict [ADR-0004](0004-try-prefix-errors.md)'s division of labour, where a panic is
a bug and a `Result` is a foreseen failure. Overflow on data you did not write is a
foreseen failure, so it should be *asked as one*, which is what this decision makes
possible. Overflow on data you did write is still a bug, and still panics.

**Not `int_max` and `int_min` constants.** They were the rehearsal's tool for building
these guards by hand, and this decision removes the reason to build them. Exposing them
anyway would invite exactly the hand-written sign analysis that is the thing being deleted,
and the bounds of `Int` belong to a story about sized integer types that
[ADR-0013](0013-numeric-semantics.md) defers to the FFI milestone. A program that wants a
saturating sentinel writes the bound it means.

**Not a `wrapping_` family.** [ADR-0013](0013-numeric-semantics.md) anticipates one when
profiling demands it, and profiling has not. Wrapping is a different request from
answering: it wants a wrong number quickly, and nothing in the corpus has asked.

## Revisit if

A checked call in a hot loop costs measurably more than the trapping operation plus its
overflow check, which would mean the `Option` is not being unwrapped into a branch the
backend can see. The answer would be lowering, not a change to the surface. Separately, if
programs are found writing the same `match` from `Option` to `Result` at every call site,
the answer is one conversion function on `Option`, not an error payload here.
