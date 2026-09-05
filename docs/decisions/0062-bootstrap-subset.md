# ADR-0062: The Bootstrap Subset and the Standard Library It Needs

- Status: accepted; driver boundary, portable exit law, and whole-machine termination
  completed by [ADR-0083](0083-one-runtime-driver.md)
- Date: 2026-08-25
- Amends: [ADR-0028](0028-stdlib-scope.md)
- Amended by: [ADR-0127](0127-self-hosting-closes-the-compiler-not-the-runtime.md) (the subset widens under its own Revisit-if once concurrency and
  effect rows hold at the Foundation Baseline)

## Problem

[ROADMAP.md](../../ROADMAP.md) sequences v0.4 as self-hosting and never says which Wizzy the
self-hosted compiler is allowed to use. That is a decision, not a discovery, and it sets
what must be **stable** rather than merely working: bootstrapping means the old syntax
builds the new compiler, so every feature in the subset is frozen for the duration.

Separately, `std` cannot host a compiler at all. There are 60 builtins; `std` is `fs`
(`read_text`, `write_text`, `exists`), `env`, `io.read_line`, `time` and `random`. Three
gaps are hard blockers:

| Missing | Why v0.4 needs it |
| --- | --- |
| Directory enumeration | `wzi build` walks `src/`; a self-hosted compiler cannot find its own inputs |
| stderr | `print` writes stdout only, and diagnostics must not share a stream with program output |
| Exit codes | `wzi check` must fail a CI run, and Wizzy cannot set one |

## Decision

### 1. The bootstrap subset

**In:** generics ([ADR-0012](0012-generics-in-v01.md)), `resource`
([ADR-0025](0025-resource-cleanup.md)), and `uses` clauses
([ADR-0008](0008-effects-dial-3.md)) — together with everything v0.1 and v0.2 already
carry.

**Out:** structured concurrency (`spawn`, `scope`) and effect rows in function types
([ADR-0037](0037-surface-forks.md) §4).

The bootstrap compiler is single-threaded, and the concurrency model and effect
polymorphism stay free to change through v0.5.

### 2. The three stdlib additions

- **`fs.list_dir(path)`** — under the existing `fs` effect.
- **`io.eprint(text)`** — under the existing `io` effect. A separate effect for stderr was
  considered and refused: keeping diagnostics off stdout is a correctness requirement, not
  an authority distinction.
- **Exit codes.** `main` may return `()` or `Result<(), E>`. An `Err` is printed and exits
  non-zero. `exit(code) -> Never` sets a specific code from anywhere, under a **new `proc`
  effect**.

```wzi
fn main() -> Result<(), AppError> uses fs, io {
    let cfg = try load("app.toml")
    run(cfg)
    Ok(())
}

if args.len() < 2 {
    io.eprint(usage())
    exit(2)
}
```

Each capability ships with its simulated twin per
[ADR-0030](0030-deterministic-simulation.md); simulated `exit` records the code rather than
ending the process.

## Rationale

The subset line falls between what a compiler is *made of* and what a compiler could *show
off*. Generics are unavoidable — `List<Token>` and `Map<String, Symbol>` are its spine, and
they are prelude types you cannot opt out of. `resource` is modest and exactly the shape a
file handle wants. `uses` already exists and already works.

Concurrency and effect rows were excluded because including them costs a hard freeze on two
models that are still young, in exchange for a compiler that is a fuller demonstration.
Parallel checking is a later optimisation, and a compiler is mostly first-order over its own
data, so effect polymorphism buys little there. The wider subset remains the more
*informative* choice and is the one to take if the concurrency model settles before v0.4
starts.

Going narrower — dropping generics, or dropping `resource` in favour of
`fs.read_text` — was refused. A monomorphic bootstrap compiler is painful to write and
unrepresentative of real Wizzy, which defeats half the purpose of self-hosting.

On exit codes: `main` returning `Int` (C and Go's shape) gives complete control and makes
`try` unusable at the top level, so every program's entry point becomes a `match` — the
opposite of what [ADR-0004](0004-try-prefix-errors.md) is for. `exit()` alone has the same
defect. `main` returning `Result` alone cannot express exit code 2, which `wzi check` needs.
The pair covers both without either being a workaround for the other, and it is the set Rust
ships.

`proc` is a new effect name rather than a reuse of `env`, because ending the process is
authority of a different kind from reading configuration, and
[ADR-0008](0008-effects-dial-3.md) makes effects the place that distinction is visible.

## Revisit if

The concurrency model and effect rows are stable and shipped before v0.4 opens. Then the
subset should widen to include them, since the argument for excluding them is entirely about
freezing immature designs and not about the compiler's needs.
