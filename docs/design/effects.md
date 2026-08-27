# Design: Effects — Always Visible, Machine-Maintained ("Dial 3")

Decision: [ADR-0008](../decisions/0008-effects-dial-3.md), amended by
[ADR-0018](../decisions/0018-research-pass-refinements.md) after the adversarial
research pass ([research/effects.md](../research/effects.md)).

**The normative surface is [spec/13](../spec/13-effects.md).** What a clause means, what
the compiler checks, and what is not built yet are settled there; this document is the
rationale — why Dial 3 rather than the four alternatives, why suspension is never
displayed, why mocking is capability values and not handlers. Where the two differ, the
chapter is right and this is stale.

**Status: enforced.** Set-based rank-1 inference over the call graph, both-directions
clause checking, machine-applicable fixes behind `wzi fix`, sorted-and-rolled-up
canonical rendering in `wzi fmt`, and `wzi effects` over the same analysis. The two
pieces still outstanding are named where they appear below: effect *rows in types*
(§Function types) and capability-value mocking (§Effects power determinism), both of
which need the v0.3 capability runtime.

## The model

An **effect** is a static label describing what running a function may do to the world:
`io`, `fs.read`, `fs.write`, `net`, `proc`, `time`, `random`, `state` (touches a
`Shared<T>`), `ambient` (uses convenience-mode default authority —
[authority.md](authority.md)). Effects are **transitive**: a function has the union of
its own primitive effects and those of everything it calls.

Suspension (`suspend` — may yield the green thread) is an accepted internal fact and is
**never displayed** in `uses` clauses: under green threads nearly every I/O effect implies
it, so displaying it would be a tautology that doubles diff churn and quietly re-introduces
function coloring — the research pass's sharpest finding. It is not yet tracked by the
compiler. Its consumer and surface await explicit resolution of ADR-0018's `@nosuspend`
proposal against the later permanent closure of `@`.

Wizzy's rule — the strongest honest setting:

1. **Every effectful function's signature shows its true, complete effects** in a `uses`
   clause. A **bare signature is a compiler-verified proof of purity.**
2. **Humans never maintain the clauses.** The compiler always knows the real effect set;
   `wzi fix` and IDE integration insert and update `uses` clauses automatically. A
   missing or stale clause is a compile error whose fix is one keystroke.
3. The clause is a **contract, checked in both directions**: claiming effects you don't
   have is an error (dead permission), having effects you don't claim is an error
   (dishonest signature).

```wzi
fn score(user: User) -> Int { ... }              // bare = provably pure

fn save(r: Report) -> Result<(), fs.Error>
    uses fs.write
{ ... }

fn main() uses io, fs.write, net { ... }          // the whole truth, at every level
```

Why this beats the alternatives: fully-inferred/invisible effects mean a dependency
update can silently start exfiltrating data (the type system knew; no human saw);
declare-only-at-public-boundaries hides effect creep inside modules. Dial 3 costs a
little signature length and buys total honesty — and the *machine* pays the bookkeeping,
which is Wizzy's core thesis operating as designed.

## Effect namespacing and extensibility

- Dotted hierarchy: `fs.read` and `fs.write` roll up to `fs`; `uses fs` grants both.
- **The compiler has no built-in effect list.** Effects are *declared* where their
  primitives live: `std.fs` declares `fs.*`, `std.net` declares `net`. A third-party AI
  library declares `effect ai` and its `ask` primitives carry `uses ai` — the language
  never hard-codes `ai` (or anything else). New domains extend the system without
  compiler changes.
- **An effect belongs to the module that declared it.** It may be declared once; `pub
  effect` exports the name, and a private one is only nameable where it was written. A
  module may not declare an effect under a namespace it does not own — otherwise
  `effect io.extra` would let a body doing real `io` hide behind a name it invented.
  For the same reason, **only a pure namespace rolls up**: `fs` is a namespace, so
  `fs.read` + `fs.write` renders as `fs`, but `io` is an effect a primitive carries, so
  a declared `io.ask` never renders as `io`.
- **One effect set has one spelling.** A clause is checked against the canonical
  rendering as written, so `uses fs.read, fs.write` is corrected to `uses fs` — which is
  what lets `wzi fmt` (which sorts) and `wzi fix` (which rolls up) agree without the
  formatter knowing the effect forest.
- Higher-order functions are effect-polymorphic implicitly: `map(f)` has whatever effects
  `f` has. The programmer writes nothing; the machinery (set-based effect inference —
  sound and decidable at rank 1, per Koka/Flix) lives in the compiler. Explicit
  effect-polymorphism syntax is deliberately absent.

## Function types: where effect syntax does appear

The research pass confirmed what every effect-typed language discovered: the "never
write effect syntax" promise must draw its honest boundary at **functions stored in
data**. The rule (Flix's, proven livable):

- A bare `fn(A) -> B` type in **parameter position** is implicitly effect-polymorphic —
  callbacks and HOFs never need annotation, and a bare-looking `map` signature is
  *polymorphic*, not pure. Documented loudly.
- A bare `fn(A) -> B` in a **struct field or return position** means **pure**. Storing
  or returning an effectful function writes the effect into the type:
  `on_click: fn() -> Unit uses net` (parenthesised when there is more than one:
  `uses (net, fs.write)`, so its comma cannot be read as a parameter separator).
  This is the only place effect syntax is ever hand-adjacent — and `wzi fix` writes
  these too. **Not yet implemented**: the row parses and is refused with a note; until
  it lands, an effectful function value may be called, bound, or passed as an argument,
  but not stored or returned.
- Trait method declarations may carry `uses` bounds (an effect budget impls must fit).

## Machine-maintenance hygiene

The failure modes of generated annotations (F# signature files' drift, diff noise,
review blindness) are designed against, not hoped away:

- Canonical formatting: sorted effects, deterministic layout, `uses fs` rollup when all
  sub-effects are present — the formatter and fixer can never disagree.
- A **semantic merge driver for `uses` lines** ships with the toolchain from day one.
- CI distinguishes **effect added** (requires human acknowledgment, reviewed like a
  lockfile change) from **effect removed** (auto-cleaned silently). Annotation blindness
  is prevented by making only the dangerous direction demand attention.
- `debug.trace(...)` is a blessed, effect-exempt intrinsic (flagged in release builds) —
  debugging never triggers a signature-rewrite cascade.

## Panics are not effects

Panics (bugs, overflow, bad indexing) are untracked aborts — a `panics` effect would end
up on nearly every function and prove nothing. Recoverable failure is already visible as
`Result`. See [spec/07-errors.md](../spec/07-errors.md).

## Effects power determinism and testing — via capability values, not handlers

Because `time`, `random`, and `net` are effects backed by capability records, `wzi test`
swaps implementations: fake clock, seeded randomness, recorded network —
`with time = FakeClock(start: 0) { body }`. These are **tail-resumptive capability
values** (a fake clock is just a record of functions), *not* delimited-continuation
effect handlers: multi-shot continuations are permanently out of the language — they
duplicate stack references, which is poison for the non-atomic refcounting memory model
([research/effects.md](../research/effects.md)), and mocking never needs them.
Generators, if ever wanted, arrive as green-thread coroutines instead. (**Not yet
implemented**: it needs the capability values of v0.3.)

## The core semantics: effects are capture sets

Committed by [ADR-0023](../decisions/0023-theory-first.md) (upgraded from a watch item):
internally, **a function's effect is the set of capability values its body may use** —
its capture set, the direction the 2025-26 literature converged on (Scala Capless,
OOPSLA 2025; Rows-and-Capabilities-as-Modal-Effects, 2025). The `uses` clause is the
surface rendering of that set; nothing about the Dial-3 experience changes. What this
buys:

- Effects and capabilities ([authority.md](authority.md)) are **one theory at the
  core**, not two coordinated layers — `uses fs.read` means "may use an `fs.read`-class
  capability," and the effect-soundness theorem ([formal.md](formal.md)) is stated once.
- Derived manifests gain a path from best-effort scopes to **soundness-backed** scopes
  via capture tracking — the exact pressure the research predicted.
- If modal effect types mature (OCaml's line), retargeting is a core swap behind an
  unchanged surface.

## What effects are not

Effects say what code *can do* — they are not authority. Whether code *may* do it is the
capability layer: [authority.md](authority.md). The pairing: effects make behavior
auditable at compile time; capabilities make authority controllable at run time; the
`wzi capabilities` manifest is derived from effects, never hand-written.
