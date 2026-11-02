# ADR-0004: `try` Prefix for Error Propagation

- Status: accepted (amended by ADR-0018)
- Date: 2026-08-23

## Problem
The draft left propagation syntax "open", but `Result` is in the v0.1 MVP and the example
corpus includes error handling — it cannot stay open.

## Decision
Swift-style **`try` prefix**: `let cfg = try parse(text)` unwraps `Ok` or immediately
returns the `Err` from the enclosing function, which must therefore return `Result`.
Rust's postfix `?` is not adopted; `?` stays reserved punctuation.

## Rationale
Failure points scan down the left edge of a function — readability-first, matching the
Python-feel goal. Chosen by the language owner after seeing both side by side. Panics
remain the second channel for bugs, uncatchable and untracked (no `throw` effect — see
[brief-audit](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/archive/brief-audit.md) defect 11).

## Revisit if
Corpus evidence that long fallible call chains (`try a(try b(try c(x)))`) are common
enough to hurt — the mitigation would be method-position sugar, not switching to `?`.
