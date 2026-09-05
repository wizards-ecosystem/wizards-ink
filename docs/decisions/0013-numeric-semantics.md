# ADR-0013: Numeric Semantics

- Status: accepted
- Date: 2026-08-23
- Superseded in part by: [ADR-0134](0134-systems-numerics-and-bytes-are-ordinary-types.md) (the deferral of sized and unsigned types to the FFI
  phase: they are ordinary types)

## Problem
The draft said only "Int, Float" — no width, no overflow behavior, no division rules; its
FFI example used a `UInt` type that existed nowhere. A language whose thesis is "the
compiler proves mundane things" cannot ship silent wraparound.

## Decision
`Int` is 64-bit signed; **overflow traps (panics) in every build mode** — no wrapping, no
debug/release divergence. Integer division/modulo by zero traps; division truncates
toward zero. `Float` is IEEE 754 binary64 with standard IEEE semantics. No implicit
Int↔Float conversion. Sized/unsigned types (`Int32`, `UInt`, …) are deferred to the FFI
milestone; explicit wrapping/saturating operations arrive as stdlib methods
(`a.wrapping_add(b)`) when profiling demands them.

## Rationale
Deterministic, backend-independent semantics (a Wasm build and a native build must agree);
traps match the "bugs panic" failure model. Arbitrary-precision default was rejected for
predictable performance; wraparound was rejected as the classic silent-corruption bug.

## Revisit if
Hot-loop overflow-check costs show up in the v0.2 benchmark gate — mitigation is
compiler-proven-in-range elision (the refinement-checking research direction), never
changing the default semantics.
