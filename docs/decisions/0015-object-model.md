# ADR-0015: Object Model — Structs + Traits + ADTs; `resource` as Contract

- Status: accepted
- Date: 2026-08-23

## Problem
The draft committed to structs/traits/enums in one section, then reopened "structs+traits
vs classes vs protocols?" as an open question in another. Separately, its explicit
`resource` keyword and its inferred-uniqueness optimization were two uniqueness systems
with no stated boundary.

## Decision
The object model is **structs + enums + traits** (traits implemented in v0.2; `Show`,
`Eq`, `Ord`, `Hash` first). No classes, no inheritance — composition and traits. And the
uniqueness boundary is: **`resource` is a semantic contract** (linear, non-copyable,
must-consume, deterministic reverse-order cleanup — including on panic; these are public
API and produce compile errors), while **uniqueness/borrow inference is a pure
optimization** that never changes meaning, never errors, and surfaces only via opt-in
`wzi explain-memory`. Full design: [../design/resources.md](../design/resources.md).

## Rationale
ADT + trait composition is the modern consensus (Rust/Swift protocols) and matches
exhaustive matching; inheritance conflicts with value semantics. The contract/optimization
split is what keeps "no ownership annotations for ordinary code" true while still
catching real use-after-close bugs on genuinely unique values.

## Revisit if
Not expected; trait-system details (coherence rules, generic bounds syntax) get their own
ADRs in v0.2 design.
