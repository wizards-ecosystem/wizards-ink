# ADR-0012: Restricted Generics in v0.1

- Status: accepted (amended by ADR-0018); generic duplication and structural linearity
  amended by [ADR-0082](0082-linearity-is-structural.md); polymorphic recursion amended by
  [ADR-0230](0230-native-code-is-built-ahead-of-time-and-runs-only-what-it-compiled.md)
- Date: 2026-08-23

## Problem
The draft's v0.1 list included `Result`, `Option`, and lists — all generic types — while
omitting generics from the list, and simultaneously left the entire generics strategy as
an open question.

## Decision
Generics are **in v0.1**, restricted: generic structs, enums, and functions with **no
trait bounds** (bounds arrive with traits in v0.2). `Option`/`Result` are ordinary
prelude enums, not compiler builtins. The interpreter type-checks generically (no
monomorphization needed to run); **monomorphization is decided now for compiled
backends** — the open question is closed except for possible size-tuning much later.

## Rationale
You cannot type-check `Ok(data)` without a generics strategy; special-casing
Option/Result would poison the "small core, honest library" claim. Monomorphization
matches the predictable-performance philosophy and the Perceus memory design (reuse
analysis wants concrete layouts).

## Revisit if
Binary-size problems at scale — the answer would be selective dictionary-passing for
polymorphic-cold code, an implementation detail, not a semantic change.

**Amended 2026-12-05 by [ADR-0230](0230-native-code-is-built-ahead-of-time-and-runs-only-what-it-compiled.md).**
Monomorphization happens in the frontend, from `main`. A function whose instances would embed one
another without end (polymorphic recursion) has no finite set of instances, so it keeps one erased
instance that takes dictionaries, as the VM runs every generic body; every other instance is
monomorphized.
