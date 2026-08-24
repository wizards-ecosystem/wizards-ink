# ADR-0002: `let`/`var` Keywords Always Required

- Status: accepted
- Date: 2026-08-23

## Problem
The draft brief contradicted itself: §9/§44 created variables with bare `dx = ...` while
§10 used `let name = ...`. Create-vs-assign ambiguity, silent typo-bindings, and unclear
shadowing all hang on this.

## Decision
Creating a variable **always** takes a keyword: `let` (immutable) or `var` (mutable).
Bare `=` only assigns to an existing `var`; assigning to an unknown name is a compile
error. Immutable is the default posture: `let` unless mutation is needed.

## Rationale
Unambiguous for humans, tools, and AI agents; typos become errors instead of new
variables; mutability is visible at every declaration site. Bare-assignment (Python) was
rejected for the typo/ambiguity class; Go's `:=` was rejected as needing a separate
mutability marker anyway. Chosen interactively by the language owner.

## Revisit if
Not expected. Corpus evidence that `let` noise measurably hurts readability would be the
only trigger, and the bar is high.
