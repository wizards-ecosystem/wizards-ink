# ADR-0010: Compiler-Optimized Reference Counting + Reuse Analysis

- Status: accepted (amended by ADR-0018, ADR-0032, ADR-0086, and ADR-0176)
- Amended by: [ADR-0209](0209-observable-cleanup-is-lexical.md) (last-use frees hold for a value that cannot reach a channel; one that may is released at its lexical point)
- Amended by: [ADR-0018](0018-research-pass-refinements.md),
  [ADR-0032](0032-shared-acyclic.md) (Shared/cycle policy),
  [ADR-0086](0086-native-execution-holds-the-performance-gate.md) (measured gate path),
  [ADR-0176](0176-performance-numbers-are-information-not-doors.md) (the revisit clause reads a comparison, not a gate)
- Extended by: [ADR-0146](0146-a-literal-string-is-rooted-for-the-life-of-the-process.md)
  (an immortal node's count is never written, so host threads may share it read-only)
- Date: 2026-08-23

## Problem
The draft left memory management as its biggest open question. The language owner
directed a research pass over 2023–2026 state of the art (Perceus/Koka, Lean 4, Swift,
Nim ARC/ORC, Lobster, Vale, Mojo, Verona, Erlang/BEAM, Pony ORCA, MPL, Go's GC, Zig,
plus Rust/C community sentiment) and a decision.

## Decision
**Precise, compiler-inserted reference counting with reuse analysis** (the Lean 4 / Koka
Perceus engine) under the value-semantics surface. Non-atomic counts by default
(thread-confined values); deep-copy or atomic-promotion only at `Shared<T>`/channel
boundaries; the refcount doubles as the COW uniqueness oracle; deterministic last-use
frees; zero programmer annotations ever. Cycles are only reachable via `Shared<T>`
+ closures: v1 ships `Weak<T>` + a debug-mode cycle detector; a Nim-ORC-style collector
statically restricted to `Shared`-containing types is the escape valve if evidence
demands. v0.1 placeholder: Rust `Rc` + `make_mut` behind a `Value`/`Heap` abstraction.

## Rationale
The only candidate where one mechanism serves reclamation, COW, in-place reuse, and
deterministic destruction; production-proven engine (Lean 4) and surface (Swift);
pause-free and Wasm-clean; courts exactly what the Rust-fatigued and C communities each
say they want. Full analysis: [../design/memory.md](../design/memory.md).

## Revisit if
The benchmark gate in design/memory.md (churn/COW/fan-out vs Go, Nim, Swift) misses by a
wide margin after reuse + elision are implemented — then per-thread tracing heaps get a
prototype and a superseding ADR carries the numbers.
