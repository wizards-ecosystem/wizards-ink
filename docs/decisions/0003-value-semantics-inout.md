# ADR-0003: Value Semantics + Explicit `inout`

- Status: accepted (amended by ADR-0018 and [ADR-0164](0164-a-query-reads-its-receiver.md), which adds the non-consuming `read` parameter mode)
- Date: 2026-08-23

## Problem
The draft brief never said whether structs copy or alias on assignment — the largest
semantic hole in the document. Lists in the MVP make it unavoidable on day one.

## Decision
Every v0.1 type has **value semantics**: assignment, passing, and returning are
semantically copies; mutation is never observable through another variable. In-place
mutation across a call is explicit at both ends: `inout` parameter, `&` at the call site,
with compile-checked exclusivity. Shared mutable state exists only through future
explicit constructs (`Shared<T>`, actors) — never by accident.

## Rationale
Kills the mutation-at-a-distance bug class; makes data-race freedom structural rather
than something each programmer maintains — a property that is **not yet `specified`**,
because the calculus it would be stated in is not written
([ADR-0042](0042-theory-sequencing.md)); is the precondition for the memory design's
uniqueness/reuse analysis (ADR-0010). Copy-on-write
plus that analysis makes the copies free in practice — Swift proves the surface model at
scale. Reference semantics was rejected as undermining every downstream guarantee the
language is built on.

## Revisit if
Effectively never — half the design stack sits on this. A superseding ADR would be a
different language.
