# Wizzy Spec, 13. Effects (v0.2)

Decision: [ADR-0008](../decisions/0008-effects-dial-3.md), with
[ADR-0034](../decisions/0034-effect-versioning.md) on versioning and
[ADR-0038](../decisions/0038-signature-disclosure.md) on what gets written into source,
and [ADR-0080](../decisions/0080-uses-projects-nominal-captures.md) on the full capture
summary and its authority projection, with
[ADR-0103](../decisions/0103-uses-merge-is-base-aware.md) governing semantic merges.
Design and rationale: [design/effects.md](../design/effects.md).

An **effect** in source is a nominal authority kind a function may exercise: `io`,
`fs.read`, `fs.write`, `net`, `env`, `time`, `random`. A function's `uses` clause names
the authority projection of its full capture summary, and the clause is a **promise**,
which is the whole of why it is written down at all. `random` is the authority to draw
from a seeded, replayable generator, never a secure one: what `std.random` promises is
stated with its inventory ([prelude inventory](prelude-inventory.md)). The secure source
is decided and not yet built: `std.secrets` under the sibling effect `secrets`, which never
rolls up under `random`, lands with the standard library's outer ring at M2
([ADR-0139](../decisions/0139-secrets-are-minted-under-their-own-effect.md)).

```wzi
fn score(user: User) -> Int {
    user.points * 2
}

fn shout(message: String) uses io {
    print(message)
}
```

`score` has no clause, and that is not an omission: **a bare signature is a promise that
the function exercises no authority**. It is not by itself a proof of referential
determinism: channel state, suspension, termination, and unknown recovery are separate
derived facts.

## Private clauses are checked in both directions

Claiming less authority than a body reaches is always an error. On a non-public function,
claiming more is stale implementation detail: it spreads upward through private callers
and obscures what the current program does. Public compatibility ceilings are the
deliberate exception described below.

```wzi
fn missing(s: String) {          // error[missing-effect]: uses io but does not say so
    print(s)
}

fn dead(n: Int) -> Int uses io { // error[dead-effect]: claims io but never uses it
    n
}
```

Authority is **transitive**: a function has the union of what it exercises itself and what
everything it calls exercises. The compiler computes that across the whole call graph,
including through recursion, and holds a non-public clause to exactly it.

## The full capture summary

The same analysis retains facts that do not belong in source syntax: nominal origin and
whether authority was ambient, captured, or supplied through a parameter; higher-order
capture variables; `state`, `suspend`, `nondeterministic`, `terminate`, and `nonportable`
facets; and an unknown/top bit for unresolved marks and calls. Hover, `wzi effects`,
function-value checking, deterministic scopes, query eligibility, launch attenuation, and
manifests consume that summary.

`uses` projects only nominal authority kinds, including authority exercised through a
handed capability. A channel operation adds behavior facets but no authority kind. A
security or compatibility query that reaches unknown reports an incomplete answer and
never silently under-approximates.

## Nobody writes these by hand

`wzi fix` inserts a missing clause, deletes a dead one, and rewrites one that is spelled
uncanonically. The compiler always knows the inferred authority projection, so the diagnostic for a wrong
clause is one keystroke from correct.

That is what makes a promise cheap enough to be everywhere. It is not what makes it a
promise: `uses` is written into source because a caller depends on it, not because the
compiler happens to know it ([ADR-0038](../decisions/0038-signature-disclosure.md)).
Facts the compiler infers and nobody promises, such as an allocation badge or a dataflow label,
are shown on hover and in `wzi effects`, and are *not* written into the file. Writing one
by hand is how a fact becomes a promise, and then the compiler holds you to it.

## One set has one spelling

Effect declarations are nominal module items displayed through a dotted hierarchy.
`fs.read` and `fs.write` roll up to `fs`, and `uses fs` grants both members of the sealed
module interface:

```wzi
fn both(path: String) uses fs {       // not `uses fs.read, fs.write`
    let _ = fs.read_text(path)
    let _ = fs.write_text(path, "x")
}
```

A clause is checked against the canonical rendering: sorted, and rolled up when every
effect under a namespace applies. Writing `uses fs.write, fs.read` is
`uncanonical-effects`, with the fix. One spelling per set is what lets `wzi fmt`, which
sorts, and `wzi fix`, which rolls up, agree without the formatter knowing anything about
effects. The semantic merge driver handles independent clause maintenance with a
base-aware set merge; it deliberately conflicts when combining public additions would
create compatibility headroom neither side approved
([ADR-0103](../decisions/0103-uses-merge-is-base-aware.md)).

Only a *namespace* rolls up. Membership is sealed by the compiled module interface; adding
a public child is an authority/interface change rather than a silent widening of old
source. Equal text declared by unrelated modules is not equal authority. `fs` is a
namespace, so `fs.read` and `fs.write` render as `fs`; `io` is an effect a primitive
carries, so a hypothetical `io.ask` would never render as `io`; otherwise a body doing
real `io` could hide behind a name it invented.

## Function parameters are effect-polymorphic

A bare `fn(A) -> B` in **parameter position** carries whatever the function passed to it
carries. Nothing is written, by anyone:

```wzi
fn run(f: fn()) {                 // no clause, and not pure
    f()
}

fn main() uses io {
    run(fn() { print("hi") })     // `run` is io *here*
}
```

`wzi effects` says so directly: `run: authority-free + whatever f does`. Adding `uses io` to `run`
is `dead-effect`, because `run` does no `io`; its argument does, at each call site that
passes one.

A bare `fn(A) -> B` in **data**, meaning a struct field or a return type, means authority-free. Storing
or returning an effectful function is `escaping-effectful-fn`. This is the one place the
promise "you never write effect syntax" draws a boundary, and it is drawn where every
effect-typed language has drawn it.

Behavior facets remain exact while a concrete value is flow-sensitive. Erasing one behind
a structural annotation makes its facets unknown; a deterministic or query-safe context
then rejects the unknown rather than assuming the value cannot suspend or observe state.

## `pub` may reserve headroom

A `pub` function may claim an effect it does not yet use. Its clause is its public API,
and widening one later is a breaking change for every caller
([ADR-0034](../decisions/0034-effect-versioning.md)), so a library may reserve room:

```wzi
pub fn later(n: Int) -> Int uses io {
    n
}
```

This is not `dead-effect`, and it is not silent either: `wzi effects` renders it
`later: authority-free (reserves io)`. Reservation is only for `pub`; inside a module, a dead
clause is a dead clause.

## What is not an authority effect

**Panics are not effects.** A panic is a bug (an overflow, an index out of bounds, a failed
`assert`), and a `panics` clause would end up on nearly every function and prove nothing.
Recoverable failure is already visible in the type, as `Result`
([chapter 7](07-errors.md)).

**Suspension is not displayed.** The accepted model reserves an internal `suspend` fact
for functions that may yield the green thread, never a public `uses` label: under green
threads nearly every I/O effect implies it, so showing it would be a tautology that
doubles diff churn and quietly re-introduces function colouring. The compiler tracks it
in the full summary. [ADR-0078](../decisions/0078-contracts-use-clauses-not-closed-syntax.md)
supersedes `@nosuspend`: non-suspension is inferred and checked at contexts that require
it, with no source annotation.

**A `test` block needs no clause.** A test may do anything; it is not something another
function calls.

## Declaring an effect

The compiler hard-codes no effect list. An effect belongs to the module that declares it:

```wzi
pub effect ai
```

It may be declared once per owning module, and `pub` exports the name. A dotted declaration
creates prefixes in that module's nominal effect tree; it does not extend an equal-spelled
tree from `std` or another module. This lets a third-party library extend the system
without impersonating another module's authority or requiring a compiler change.

## What is not here yet

- **A user-declared effect cannot be performed.** `effect ai` declares the name and a
  `pub` signature may reserve it, but effects reach a function through *primitives*, and
  every primitive today is a compiler builtin (`print` carries `io`, `fs.read_text`
  carries `fs.read`). Nothing in Wizzy source can introduce `ai`, so a private function
  claiming it is `unperformable-effect`, distinct from `dead-effect`, because no body
  can reach it and dropping the clause would undo what the author meant.

  **It needs no new rule, only the primitives.** A `pub` signature may reserve the effect
  today under [ADR-0034](../decisions/0034-effect-versioning.md)'s headroom, and a
  capability value *is* a thing that performs an effect, so when v0.3 lands, or a
  component boundary ([ADR-0026](../decisions/0026-interop-components.md)) provides one,
  this resolves itself. The same wait blocks two other things:
  [ADR-0039](../decisions/0039-ambient-boundary.md)'s obligation to promote a
  capability-passing program into the running corpus, and `examples/future/ai.wzi`,
  which declares `effect ai` and hands a capability to a client.
- **Effect rows in function types.** `on_click: fn() uses net` parses and is refused with
  a note. Until it lands, an effectful function value may be called, bound, or passed to
  a parameter the callee only calls. It may not be stored, returned, or placed in a
  container (`List<fn() -> Int>` is a data position).
- **Capability-value mocking.** `with time = FakeClock(start: 0) { ... }` is specified in
  [design/effects.md](../design/effects.md) and needs the v0.3 capability runtime.
- **`ambient`.** The convenience-mode authority effect ([design/authority.md](../design/authority.md),
  [ADR-0039](../decisions/0039-ambient-boundary.md)) is not implemented.
- **Running a call through an interface bound.** The checker holds each implementation
  under its requirement's `uses` ceiling where its conformance is declared
  (`ceiling-exceeded`), and gives a call through a bound that ceiling as authority and
  every behavior facet ([chapter 10](10-traits.md#interfaces),
  [ADR-0133](../decisions/0133-an-interface-is-conformed-to-explicitly.md)). Running such
  a call waits for G-046's execution stage, so a program with an interface bound is
  refused with `unexecuted-bound`.
