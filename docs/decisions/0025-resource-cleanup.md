# ADR-0025: What "Must Be Consumed" Means at a Non-Local Exit

- Status: accepted historically; natural-end rejection, container prohibitions, named
  wrapper exceptions, and named-exit-only cleanup superseded by
  [ADR-0082](0082-linearity-is-structural.md); what a `close` must do with its own
  argument superseded by
  [ADR-0170](0170-a-close-takes-its-argument-apart-and-never-closes-it-again.md)
- Date: 2026-08-24
- Refines: [ADR-0015](0015-object-model.md) §resources

## Problem

[ADR-0015](0015-object-model.md) says a `resource` "must be consumed": *every path
through a scope either moves the resource onward or reaches its `close`/consuming method;
forgetting one is a compile error (not a silent finalizer)*. It also says that on a panic
"their cleanup runs in reverse declaration order before the abort completes".

Implementing that exposed a question the ADR never answers: **is an early exit a path?**
Wizzy has four of them — `return`, a failing `try`, `break`, `continue` — and the two
readings give very different languages.

Read strictly, an early exit is a path, so it must consume. That makes `resource` and
`Result` — the two things every I/O API uses together — unable to compose:

```wzi
var a = try open(first)
var b = try open(second)     // error: `a` is live and this `try` may return
```

Two open files at once becomes unwritable, which is the canonical use case the feature
exists for. Read loosely, an early exit cleans up silently, and the ADR's "not a silent
finalizer" appears to be contradicted.

## Decision

**Cleanup is automatic on every non-local exit; falling off the end of a scope with a
live resource stays a compile error.**

- `return`, a failing `try`, `break`, `continue` and a panic each close whatever they
  leave behind, in **reverse declaration order** — newest first.
- Reaching the end of a block with a resource still live is `resource-not-consumed`.
- Every resource type needs exactly one `fn close(r: T)` in the module that declares it.
  That is what an abandoning path calls; a resource type without one is a compile error
  at the declaration.

The line is not arbitrary, and it is the reason the ADR's "silent finalizer" clause and
this decision do not conflict:

- **At the end of a scope the compiler cannot know what you meant.** A transaction has
  `commit` and `rollback`; a file has `close` and `close_without_flush`. Picking one
  silently is exactly the finalizer bug ADR-0015 rules out, so the compiler makes you say
  which.
- **A non-local exit is abandonment, and abandonment has one right answer.** The value is
  not being used for anything; it is being dropped on the way out. There is nothing for
  the programmer to decide, and threading `close` through every `try` is precisely the
  ceremony `try` was introduced to remove.

The cleanup is not a finalizer in the sense ADR-0015 warns about: it runs at a program
point the compiler can name, in a deterministic order, and the exact set of values is
computed at compile time rather than discovered at runtime.

## Consequences

- A `close`'s own body may not abandon its argument to itself — that would be infinite
  recursion — so `close` has to consume its argument on every path
  (`resource-close-escape`).
- The implicit call is a call: its effects join the caller's, so a `uses` clause still
  tells the whole truth ([design/effects.md](../design/effects.md)).
- `Option<T>` and `Result<T, E>` may carry a resource — they are how absence and failure
  are spelled, not containers that could duplicate one — and a value of such a type is
  linear too. It has no `close` of its own, so a path that abandons one is an error:
  unwrap it first.
- **Panic-time cleanup is not implemented in v0.2.** The other four exits are statically
  known program points; a panic is not, and running guest code while the machine unwinds
  needs the same re-entrant teardown the memory engine's drop machinery introduces. It
  lands with that milestone ([ROADMAP](../../ROADMAP.md)), and until then a panic aborts
  without closing what was live.

## Revisit if

Real programs show a case where the end-of-scope error is noise rather than a caught bug
— for example, if a convention emerges where `close` is the only consuming operation any
resource ever has, which would make the asymmetry above pointless.
