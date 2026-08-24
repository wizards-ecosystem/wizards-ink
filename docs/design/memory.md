# Design: Memory Management

Decision: [ADR-0010](../decisions/0010-memory-optimized-rc.md). Status: **decided** —
compiler-optimized reference counting with reuse analysis. This document records the
research, the chosen design, and the benchmark gate the bytecode VM must pass before the
engine is committed in code.

## The decision in one paragraph

Wizzy uses **precise, compiler-inserted reference counting** (the Lean 4 / Koka "Perceus"
engine) under its Swift-like value-semantics surface. Counts are **non-atomic by
default** because values are thread-confined; crossing a channel or entering `Shared<T>`
either deep-copies (small values) or atomically-promotes the object graph. The compiler
elides the large majority of count operations via borrow/last-use inference and applies
**reuse analysis**: when a value is provably uniquely referenced, "functional" updates
compile to in-place mutation. The same refcount answers copy-on-write's "am I unique?"
question — one mechanism serves reclamation, COW, in-place optimization, and
deterministic destruction. Programmers never write a lifetime, ownership, or memory
annotation.

## Why this fits Wizzy (and its users)

- **One mechanism, four jobs.** Freeing memory, COW uniqueness checks, reuse/in-place
  mutation, and deterministic cleanup all read the same counter. A tracing GC would need
  refcounts rebuilt anyway just for COW.
- **Deterministic last-use frees** — what the C/systems crowd actually values
  (predictability), without manual management.
- **Zero annotations** — what the Rust-fatigued crowd asks for (the 2025 State of Rust
  survey has 41.6% of *current users* worried about complexity). Lobster demonstrates the
  posture: Rust-grade lifetime analysis used as an invisible optimizer (~95% of RC ops
  elided), never as a gatekeeper.
- **No pauses, no safepoints, no write barriers** to complicate the green-thread
  scheduler; Lean 4's two-mode (non-atomic/atomic) split is production evidence.
- **WebAssembly-friendly**: RC is plain loads/stores in linear memory — no shadow stack,
  no WasmGC dependency.

## Candidates considered

| Candidate | Verdict |
| --- | --- |
| **Optimized RC + reuse** (Lean 4, Koka, Swift surface, Nim ARC, Lobster) | **Chosen.** |
| RC + day-one cycle collector (Nim ORC) | Escape valve, not default: cross-thread cycle collection is the algorithm's hard mode; value semantics makes cycles nearly impossible anyway (below). |
| Per-green-thread tracing heaps (Erlang/BEAM, Pony ORCA, MPL) | Superb latency isolation, but loses deterministic frees, complicates Wasm, and still needs uniqueness bits for COW. Its best idea — thread confinement — is adopted *inside* the RC design. |
| Rust-style ownership (even inferred, à la Mojo) | Rejected: Mojo shows users still confront ownership concepts at API boundaries, which Wizzy rules out. |
| Vale generational references, ASAP static deallocation, interaction nets | Watched; no production evidence yet. |

## Cycles

Under pure value semantics a value cannot contain itself — heap structure is a DAG, and
RC reclaims DAGs perfectly. Swift's decade of data confirms cycles arise only through
*reference* constructs and closures, never structs/enums. In Wizzy, the only routes to a
cycle are a **`Shared<T>`** (or actor reference) reachable from itself — typically a
closure stored inside a `Shared` that captures that same `Shared`.

Plan: (1) v0.x — `Weak<T>` references plus a **debug-mode cycle detector** that reports
leaked cycles with construction traces; (2) only if real programs show meaningful leaks,
add a Nim-ORC-style trial-deletion collector whose candidate set is statically restricted
to `Shared`-containing types (O(1) registration; acyclic types pay nothing).

## v0.1 interpreter placeholder

Rust `Rc<T>` for heap payloads (`String`/`List`/`Map` buffers, closure envs), with
`Rc::strong_count == 1` / `Rc::make_mut` implementing observable copy-on-write. This
makes the *semantics* — deterministic drop order, COW behavior, `inout` exclusivity —
real from day one. All of it hides behind a small `Value`/`Heap` abstraction so the VM
can swap in raw refcount headers without touching the evaluator. Channel sends (v0.2)
start as BEAM-style deep copies — simplest correct rule. **Do not** prototype reuse
analysis or borrow inference in the tree-walker; they are IR-level optimizations that
belong in the VM compiler.

## Benchmark gate (must pass before the VM commits to the engine)

Compare against Go, Nim (ARC and ORC), and Swift:

1. **Alloc churn** (binary-trees + list/map workloads): is naive RC + reuse within ~1.5x
   of Go's bump allocator?
2. **COW mutation loop**: repeated `xs[i] = v` on unique vs shared lists — validates
   refcount-uniqueness makes value semantics cheap.
3. **Green-thread fan-out**: 100k–1M green threads passing messages, deep-copy vs
   atomic-promotion — finds the crossover point.
4. **Shared atomic stress**: N threads hammering one `Shared<T>` — quantifies worst-case
   contention accepted.
5. **Cycle leak audit**: observer-pattern graphs with closure captures — measures whether
   weak refs + debug detector suffice.
6. **Deep-drop pause**: freeing a 10M-node structure — decide if lazy/incremental drops
   are needed.
7. **Wasm smoke test**: the RC runtime compiled to linear memory, early.

## Revisit if

Gate benchmarks 1–3 miss by a wide margin *after* Perceus-style reuse and Lobster-style
elision are implemented — then per-thread tracing heaps (candidate 3) get a prototype.
Recorded as a superseding ADR only with those numbers in hand.
