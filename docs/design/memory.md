# Design: Memory Management

Decision: [ADR-0010](../decisions/0010-memory-optimized-rc.md), amended by
[ADR-0018](../decisions/0018-research-pass-refinements.md) after the round-2 deep dive
([research/memory.md](../research/memory.md)). Status: **decided** — compiler-optimized
reference counting with reuse analysis. This document records the research, the refined
engine specification, and the benchmark gate the bytecode VM must pass before the engine
is committed in code.

## The decision in one paragraph

Wizzy uses **precise, compiler-inserted reference counting** (the Lean 4 / Koka "Perceus"
engine) under its Swift-like value-semantics surface. Counts are **non-atomic by
default** because values are **green-thread-confined** — sound under work-stealing
migration because the scheduler's park/steal/resume handoff establishes the required
happens-before edge (a documented, stress-tested contract; see below). Crossing a channel
**moves** a uniquely-held value (zero copy, zero atomics) and deep-copies an aliased one;
only `Shared<T>`/actor construction atomically promotes an object graph. The compiler
elides the large majority of count operations via borrow/last-use inference and applies
**drop-guided, frame-limited reuse analysis** (the OOPSLA 2022 algorithm — the original
2021 Perceus reuse is explicitly superseded; it could inflate peak memory unboundedly):
when a value is provably uniquely referenced, "functional" updates compile to in-place
mutation. The same refcount answers copy-on-write's "am I unique?" question — one
mechanism serves reclamation, COW, in-place optimization, and deterministic destruction.
Programmers never write a lifetime, ownership, or memory annotation.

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
  and **never WasmGC** (a tracing object model with no interior pointers, no refcounts,
  and no drop-on-unique reuse — it cannot express this engine). The VM-compiled-to-Wasm
  backend needs nothing else from Wasm at all: green threads are heap data the
  interpreter switches itself. Only the far-future AOT-to-Wasm backend waits on the
  stack-switching proposal (Phase 3; Wasmtime has it natively), with Asyncify as the
  documented ~1.3× fallback.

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

Plan: (1) v0.x — `Weak<T>` references plus a **debug-mode cycle detector**: `Shared<T>`
cell headers reserve an ORC-style root-index slot (O(1) register/unregister); Bacon-Rajan
trial deletion runs over the candidate set on an allocation watermark, and an exit sweep
reports every surviving cycle with the allocation backtraces of its members. All of it
compiles out of release builds. (2) Only if real programs show meaningful leaks, promote
the same machinery to a release-mode Nim-ORC-style collector — the candidate set stays
statically restricted to `Shared`-containing types, so acyclic types pay nothing.

## Engine specification (refined by the round-2 research)

- **Confinement contract.** Non-atomic counts are justified by *green-thread*
  confinement, not OS-thread confinement — a green thread's objects travel with it when
  the scheduler migrates it, and the scheduler's release/acquire fence at every
  park/steal/resume is a load-bearing memory-model obligation, verified by a TSan stress
  suite that forces migration. **Biased RC is rejected** (bias keys on OS-thread
  identity — every post-migration op would hit the slow path).
- **The allocator is part of the model.** Migration makes alloc-thread ≠ free-thread
  routine; the engine requires mimalloc-style cross-thread delayed free (mimalloc is
  also Koka's allocator).
- **Immortal counts** (Python 3.13's trick): interned strings, type metadata, and
  compile-time constants carry a sentinel count — RC ops are no-ops, and they are freely
  shareable across green threads with no promotion or copying.
- **Channel-send ladder**: unique root → **move** (transfer confinement; the uniqueness
  test is the same COW oracle); aliased → deep copy. Lean-style eager `mark_mt`
  promotion happens *only* at `Shared<T>`/actor-state construction — promotion is
  irreversible (it permanently de-optimizes a structure to atomic counts), so it is
  reserved for genuinely shared data.
- **`inout` compiles as ownership threading** (`f(&x)` ⇒ `x = f(x_owned)` in the IR —
  moves are free, and reuse turns deconstruct+reconstruct into in-place mutation).
  Nested paths (`&a.b[i].c`) use **uniquify-chain** opcodes: walk the path, COW-clone
  any non-unique hop exactly once, then mutate through a raw interior pointer under
  exclusivity protection — Swift's `_modify` semantics without coroutine machinery, and
  the fix for Swift's biggest COW footgun (per-level copy-out/copy-in on nested
  updates).
- **Drop is iterative from day one** — recursive drop overflows the stack at real-world
  depths (Rust's ~300k-node lesson). The worklist is the freed objects themselves
  (pointer-reversal links in dead memory): O(1) auxiliary space. Large drops above a
  threshold go to a per-green-thread deferred-free queue drained by budget per scheduler
  tick; small drops stay eager so garbage-free promptness and reuse tokens survive.
- **The uniqueness check must see the true count** — no hidden temporary +1 may exist at
  a COW check site (Swift's `isKnownUniquelyReferenced`-takes-inout lesson, held here as
  a compiler invariant via owned/borrowed conventions).
- **Observability is a design requirement**, not tooling garnish: implicit-copy
  warnings, a "COW clone happened here" profiler event, and a `unique`-assertion
  annotation (FIP-style) — Swift's decade of COW folklore is mostly an observability
  failure.
- **The analysis is specified as inferred modes** ([ADR-0023](../decisions/0023-theory-first.md)):
  uniqueness/borrow/locality facts are stated in mode-system vocabulary (OxCaml ICFP
  2024; Lorenzen's work bridges Perceus and modes), so mode-system results transfer
  directly and a Perceus+modes hybrid is a core-level evolution, never a rewrite.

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

The ordered 12-step implementation checklist for the VM engine (allocator → RC ops →
iterative drop → Perceus insertion → drop-guided reuse → COW/uniquify-chain → scheduler
contract → channels → deferred frees → borrow inference → `Shared`/`Weak`/detector →
Wasm build) lives in [research/memory.md](../research/memory.md) §D.

## Revisit if

Gate benchmarks 1–3 miss by a wide margin *after* drop-guided reuse and borrow-inference
elision are implemented — then per-thread tracing heaps (candidate 3) get a prototype.
Recorded as a superseding ADR only with those numbers in hand.
