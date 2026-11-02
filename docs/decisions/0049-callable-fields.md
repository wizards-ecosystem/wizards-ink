# ADR-0049: A Dot-Call Prefers a Callable Field

- Status: accepted; input-local viability clarified by
  [ADR-0070](0070-dot-call-viability-is-input-local.md)
- Date: 2026-08-25
- Amends: [ADR-0020](0020-simplicity-triple.md)

## Problem

[ADR-0020](0020-simplicity-triple.md) made `a.f(b)` mean `f(a, b)`. There is no method
concept to fall back to, so a field holding a function cannot be called through a dot:

```wzi
struct Router {
    on_get: fn(Request) -> Response
}

router.on_get(req)          // error: no in-scope function `on_get` takes Router first
let g = router.on_get
g(req)                      // works
(router.on_get)(req)        // works
```

[The generated corpus](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/generated/runs/2026-08-24-opus-5.md) reported it. The entry is
the one most likely to get worse rather than stay flat: v0.3 adds effect rows in function
types ([ADR-0037](0037-surface-forks.md) §4), whose whole purpose is to make stored and
returned function values idiomatic. It is rare today only because storing functions is rare
today.

## Decision

**A dot-call forms two possible interpretations.** The field interpretation is viable when
the receiver has a field of function type that accepts the written arguments. The UFCS
interpretation is viable when an in-scope function accepts the receiver first and the
written arguments after it. Exactly one viable interpretation is called; two are
`error[ambiguous-call]`; neither keeps the ordinary field/call diagnostics.

> [ADR-0070](0070-dot-call-viability-is-input-local.md) confirms that “accepts the written
> arguments” is the complete viability boundary. Result and enclosing-expression
> constraints do not choose between input-compatible calls.

```wzi
let res = router.on_get(req)     // the field
let n   = xs.len()               // UFCS: List has no `len` field
```

Only fields whose type is a **function type** participate. A field `len: Int` does not
shadow UFCS `len()`.

**When both a callable field and an in-scope UFCS candidate match, that is
`error[ambiguous-call]`** — never a silent choice. The error names both and offers each
spelling:

```text
error[ambiguous-call]: `on_get` is both a field of Router holding
  `fn(Request) -> Response` and an in-scope function taking Router first
help: call the field       (router.on_get)(req)
help: call the function    on_get(router, req)
```

`(h.f)(x)` remains legal and unambiguous, and is what resolves an `ambiguous-call`.

## Rationale

Every language that has actually shipped UFCS or extension methods resolves the receiver's
own members first: D resolves UFCS only when `a.f` is not a member, Kotlin documents that a
member always wins over an extension, C# gives instance members priority over extension
methods, and Nim resolves the member side first. Rust looks like a counter-example and is
not one — `s.f()` there is method resolution with autoref and deref, a different mechanism,
and a field holding a closure is genuinely a different beast.

C++'s failure to ship UFCS was weighed and does not apply. The fragility recorded across
those papers was about overload resolution across candidate sets and its interaction with
ADL — making `f(a, b)` also find members, with full overload sets on both sides. "Look at
the receiver's own members first" is not the contested part.

The refused alternatives were keeping the parenthesised form, and preferring UFCS with the
field as a fallback.

Keeping it means two call syntaxes for what a reader sees as one thing, and the parentheses
are ceremony: `(router.on_get)(req)` says nothing `router.on_get(req)` does not. The
diagnostic half was built first and does teach the fix, but a good error for an arbitrary
rule is not as good as not having the rule.

UFCS-first-with-fallback was refused because it imports action at a distance in the worse
direction: importing a module that defines `on_get(Router, Request)` would silently steal
the call from the field. The field set is closed and declared with the type; the function
set is open and import-dependent. Preferring the closed one is the more predictable half.

The `ambiguous-call` error is what makes the whole thing safe, and it is the reason this
goes one step past D, Kotlin and C#. Under any bare "prefer X" rule, a declaration
elsewhere can silently change what an existing call means. Refusing the collision means such
a declaration can only ever turn a call into a compile error — never into a different
program. Implementing that rule requires both interpretations to be checked without one
probe leaking type constraints or diagnostics into the other; merely discovering two names
is not enough.

The same treatment is applied to bare variant names in
[ADR-0050](0050-construction-and-patterns.md), for the same reason.

## Revisit if

`ambiguous-call` fires often enough in real code to be an obstacle rather than a safety net.
That would mean field names and UFCS function names collide routinely, which would be
evidence that the two namespaces should be separated rather than that one should silently
win.
