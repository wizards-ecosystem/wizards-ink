# ADR-0045: `return`, `break` and `continue` Are Expressions

- Status: accepted
- Date: 2026-08-25
- Amends: [ADR-0019](0019-one-loop.md)
- Preserved by: [ADR-0117](0117-one-spelling-per-loop-intent.md)

## Problem

[04 — Expressions and Control Flow](../spec/04-expressions-and-control-flow.md) calls
`break` and `continue` "plain statements", and `return` is treated the same way. The
consequence shows up first in a match arm:

```wzi
Err(e) => return Err(e)      // error[not-an-expression]
Err(e) => { return Err(e) }  // required
```

[The generated corpus](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/generated/runs/2026-08-24-opus-5.md) reported the braces as
friction. The match arm is only where it is noticed; the cause is that three constructs
which never produce a value are excluded from every position that wants one.

The same exclusion costs more elsewhere. A guard in a binding — the shape `try` cannot
cover, because the failure is not a `Result` — has no expression form at all.

## Decision

**`return`, `break` and `continue` are expressions of type `Never`.** They produce no
value, so they unify with whatever type the position requires.

```wzi
Err(e) => return Err(e)                          // no block needed
let cfg = maybe_config ?? return Err(NoConfig)   // guard in a binding
let n = if ok { count } else { break }           // early exit from a branch
```

`Never` is exempt from the unused-result rule
([01 — Lexical](../spec/01-lexical.md)): a bare `break`, `return x` or `exit(1)` in
statement position is not a discarded value.

Nothing else about the three changes. They still take no value of their own, still carry no
labels, and `break`/`continue` still bind to the nearest enclosing loop
([ADR-0117](0117-one-spelling-per-loop-intent.md)).

## Rationale

This deletes a special case rather than adding one. The alternative that was seriously
weighed — permitting a statement in the tail position of a match arm — fixes exactly the
reported symptom and produces a rule that exists in one position and must be remembered as
such. It also leaves the binding-guard case unwritable.

Rust reaches the same place from the same direction: `return`, `break` and `continue` have
type `!`, and no special case for match arms exists there because none is needed. Wizzy
already has the type — `Never` appears throughout the checker — so this is recognising a
construct the type system could already describe.

The cost is that `return` can appear mid-expression, which weakens the left-edge scanning
[ADR-0004](0004-try-prefix-errors.md) values. It is a real cost and a small one: `try` is
the mark that has to be scannable, because failure there is *implicit control flow*, while
a `return` written mid-expression is visible as itself.

The unused-result exemption is not an exception carved out for convenience. That rule
exists to close a newline-inference hole — a stray `-c` on its own line must not be silent
dead code. A `Never` expression in statement position is not dead code; it is the
statement.

## Revisit if

A program is found where a `Never` expression mid-line genuinely obscures control flow — a
`return` buried inside a long expression that a reader misses. The answer would be a
formatter rule or a style lint, not a return to statement-only forms, since the binding
guard has no other spelling.
