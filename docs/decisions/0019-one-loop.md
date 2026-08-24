# ADR-0019: One Loop

- Status: accepted (amends ADR-0016's control-flow list and the v0.1 spec)
- Date: 2026-08-23

## Problem
The v0.1 spec had `while` and `for-in`, with `break`/`continue` reserved but
unimplemented and do-while absent. The language owner observed that while, do-while, and
for are one construct — "run a body repeatedly with an exit rule" — differing only in
where the exit check sits, and directed that a simple, readable language should have
exactly one loop.

## Decision
Wizzy has **one loop keyword, `for`, with three forms** (Go's proven model, minus the
C-style clause form):

1. `for x in xs { }` — iteration over lists, ranges, and maps
2. `for cond { }` — condition checked before each pass
3. `for { }` — infinite, exited with `break`

`break` and `continue` land in v0.1 as **plain statements**: no values, no labels
(exiting an outer loop = extract a function and `return`, revisited only on corpus
evidence). Loops are statements evaluating to `()`. `while`/`do`/`loop` are reserved
words whose only job is a one-line diagnostic pointing at `for`. Do-while is permanently
out — its use case (run first, then decide) is form 3 with a mid-body `break`, which is
clearer. Related non-change, decided at the same time: `if` and `match` both stay —
`if` answers yes/no, `match` answers which-shape; collapsing them trades readability for
minimalism.

## Rationale
Chosen by the language owner. One construct to learn; the smallest loop grammar of any
mainstream-style language; fifteen years of Go demonstrate nothing is missed. The only
cost — `for count < limit` reading slightly odd next to English "while" — fades with
days of use, and the deleted keyword pays for it forever. Note the composition win:
call-syntax constructors (ADR-0017) are what let `for cond {` parse with zero
struct-literal ambiguity machinery.

## Revisit if
Corpus evidence of real pain from missing labeled break (the bar: repeated awkward
function-extraction in the examples/stdlib) or from loops-as-statements (a recurring
mutable-flag pattern that `break value` would erase) — either would be a small additive
ADR, not a redesign.
