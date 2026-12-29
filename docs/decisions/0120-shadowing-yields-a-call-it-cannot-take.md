# ADR-0120: Shadowing Yields a Call It Cannot Take

- Status: accepted
- Date: 2026-09-03
- Amends: [ADR-0092](0092-dot-calls-reach-the-type-s-home-module.md)
- Extends: [ADR-0070](0070-dot-call-viability-is-input-local.md)
- Amended by: [ADR-0249](0249-a-new-function-cannot-silently-retarget-a-call.md) (viable farther candidates refuse the short call)

## Problem

[ADR-0092](0092-dot-calls-reach-the-type-s-home-module.md) says the current module
shadows: "if it has a **fitting** function under the name, that is the call."
[spec/05](../spec/05-functions.md) repeats it: "a **fitting** local function is the call."

The compiler did not implement that. It shadowed on a receiver-type match alone, so any
local function whose first parameter accepted the receiver took the name for that type
entirely, whether or not it could accept the call. This program is the smallest one that
shows what that costs:

```wzi
fn get(xs: List<Int>, i: Int, fallback: Int) -> Int {
    match xs.get(i) {          // meant the prelude's `get`
        Some(v) => v
        None => fallback
    }
}
```

`xs.get(i)` resolved to the function being defined, because its first parameter is
`List<Int>`. The prelude's `get` became unreachable for `List<Int>` receivers throughout
the module, including inside the body of the wrapper written to call it. The result was
`missing-arg`, then a `pattern-type` error on each arm because the call now returned
`Int` rather than `Option<Int>`, then `unreachable-arm`: four errors, none naming the
cause, on a definition that reads correctly.

This is the shape [ADR-0029](0029-marked-core.md) exists to prevent, and the trap grows
with the prelude. Every name added to the prelude is a name a program may already have
used for a wrapper.

## Decision

**Shadowing is per call, not per name.** A tier that cannot accept the call hands the
tiers it hid their turn.

A receiver sees three tiers, nearest first:

1. this module's functions;
2. for a dot-call, the `pub` functions of the receiver type's home module, together with
   the prelude's functions ([ADR-0092](0092-dot-calls-reach-the-type-s-home-module.md));
3. the prelude's builtins.

The nearest tier holding a candidate that accepts the **receiver** wins the name, exactly
as before. What is new is the next step: **if no candidate in the winning tier can accept
the call, the tiers it hid are tried, and a single viable candidate among them is the
call.** Two or more, or none, and the winning tier keeps the failure, so no fall-through
ever invents an ambiguity or hides a diagnosis.

Both spellings fall through, because
[ADR-0092](0092-dot-calls-reach-the-type-s-home-module.md) requires `area(b)` and
`b.area()` to answer the same. The tiers still differ between them: a direct call never
reaches a home module, so it falls through to the prelude only.

**A candidate rejected only for a missing bound still holds the name.** It accepted the
receiver and the author wrote it for this type, so `missing-bound` is the answer. Falling
through there would silently call something else that satisfies a bound the author's own
function does not, which is the opposite of a diagnosis.

## Rationale

The alternative was to change the words rather than the compiler: state that a local
function accepting the receiver's type takes the name outright, and add a note to the
failure saying what it shadowed. That keeps one simpler sentence, and it was rejected
because the sentence is not the one either the ADR or the specification chose, and
because the program above is not a mistake. Writing a helper that wraps a prelude
function under the prelude function's own name is ordinary, and a language whose answer
is "rename your function" has moved a cost onto every reader to save the compiler a
probe.

Nothing that resolved before resolves differently. The fall-through runs only where the
winning tier already failed, so every accepted program keeps its meaning, and the change
can only turn a rejected program into an accepted one or into a better-aimed rejection.
That is also why this lands before the syntax freeze rather than after: it widens what is
accepted, and widening is the direction a freeze closes off.

The invariant [ADR-0092](0092-dot-calls-reach-the-type-s-home-module.md) bought is
untouched. A receiver still never ends with two fitting candidates *at the same distance*,
because a type has one home module and overlapping functions inside a module are refused
where they are declared. Distance still decides, and it decides among candidates that fit
rather than among candidates that merely share a receiver type. `shapes.area(b)` stays a
readability choice rather than a repair.

The cost is a probe. It is charged only when a nearer tier won *and* a further tier also
had a candidate under that name, which is rare: most calls have no local candidate at all,
and most local candidates have no prelude namesake. Nothing is probed on the ordinary
path.

## Revisit if

- A fall-through is found selecting a candidate the author did not mean, rather than
  merely one they did not write locally. The narrower position is to fall through only
  when the winning tier's candidates cannot accept the call's *arity*, which is the case
  this decision was written for and is cheaper to explain.
- The probe shows up in compile-time measurements on real programs. The fix is to gate it
  on a cheap arity check before probing, not to withdraw the rule.
- Overload sets inside a single module stop being refused at their declarations. The
  "never two fitting candidates at the same distance" invariant depends on that, and
  without it the fall-through would need its own ambiguity rule rather than borrowing one.

**Amended 2026-12-28 by [ADR-0249](0249-a-new-function-cannot-silently-retarget-a-call.md).**
Per-call fallback still selects a farther candidate when the nearer candidate cannot
accept the written inputs. When both accept them, the short call is ambiguous instead
of selecting the nearer one.
