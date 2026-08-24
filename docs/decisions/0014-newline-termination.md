# ADR-0014: Newline-Terminated Statements

- Status: accepted (amended by ADR-0018)
- Date: 2026-08-23

## Problem
The draft said "avoid semicolons" but never gave the actual rule, used an ambiguous
two-space separator in one-line structs/matches, and even included a semicolon in one of
its own examples.

## Decision
Statements are newline-terminated; there are no semicolons. A line continues iff it ends
inside an open delimiter or with a binary operator / `=` / `=>` / `,` / `.`
(Swift/Kotlin-style). Fields, variants, arguments, elements, and match arms are separated
by newlines or commas (trailing comma always allowed); the two-space separator does not
exist. Full rules: [../spec/01-lexical.md](../spec/01-lexical.md).

## Rationale
Matches the readability goal; the continuation rule is deterministic (good for tools and
partial-program parsing) and proven in Swift/Kotlin/Go's ASI-free variants.

## Revisit if
Parser implementation finds a genuinely ambiguous production — fixed by tightening the
continuation rule, not by semicolons.
