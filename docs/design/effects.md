# Design: Effects — Always Visible, Machine-Maintained ("Dial 3")

Decision: [ADR-0008](../decisions/0008-effects-dial-3.md). Enforcement lands v0.2.

## The model

An **effect** is a static label describing what running a function may do to the world:
`io`, `fs.read`, `fs.write`, `net`, `process`, `time`, `random`, `suspend` (may yield the
green thread), `state` (touches a `Shared<T>`). Effects are **transitive**: a function
has the union of its own primitive effects and those of everything it calls.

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
- Higher-order functions are effect-polymorphic implicitly: `map(f)` has whatever effects
  `f` has. The programmer writes nothing; the machinery (effect rows) lives in the
  compiler. Explicit effect-polymorphism syntax is deliberately absent until evidence
  demands it.

## Panics are not effects

Panics (bugs, overflow, bad indexing) are untracked aborts — a `panics` effect would end
up on nearly every function and prove nothing. Recoverable failure is already visible as
`Result`. See [spec/07-errors.md](../spec/07-errors.md).

## Effects power determinism and testing

Because `time`, `random`, `net`, and `suspend` are effects, `wzi test` can swap handlers:
fake clock, seeded randomness, recorded network. Deterministic tests of "hard to mock"
code become configuration, not heroics. (Handler-swapping design lands with v0.2
enforcement.)

## What effects are not

Effects say what code *can do* — they are not authority. Whether code *may* do it is the
capability layer: [authority.md](authority.md). The pairing: effects make behavior
auditable at compile time; capabilities make authority controllable at run time; the
`wzi capabilities` manifest is derived from effects, never hand-written.
